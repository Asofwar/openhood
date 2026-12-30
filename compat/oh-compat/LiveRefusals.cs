using System;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // A game that a player started goes on after a native call that OpenHood does
    // not support. Each such call is logged once with the scripts that made it, and
    // the first one of the session shows one notification of the game.
    internal static class LiveRefusals
    {
        private const int FramesBetweenAttempts = 60;
        private const int Attempts = 5;
        private const string English = "OpenHood: the game asked for something that is not supported yet. "
            + "You can play on, but something may not work as it should. "
            + "Your next save keeps the one it replaces as a copy.";
        private const string Russian = "OpenHood: игра запросила то, что пока не поддерживается. "
            + "Можно играть дальше, но что-то может работать неправильно. "
            + "При следующем сохранении прежнее останется рядом как копия.";

        [UnmanagedFunctionPointer(CallingConvention.StdCall, CharSet = CharSet.Unicode)]
        private delegate void Trace([MarshalAs(UnmanagedType.LPWStr)] string entry);

        // The native side keeps the pointer for the whole session.
        private static readonly Trace trace = Log;

        private static bool shown;
        private static int wait;
        private static int failures;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_live_keeps_playing", ExactSpelling = true)]
        private static extern int KeepsPlaying();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_live_trace_refusals", ExactSpelling = true)]
        private static extern int TraceRefusals(IntPtr trace);

        /// Whether a player plays this session. The native side tells it from a check.
        internal static bool Start()
        {
            if (KeepsPlaying() != 1)
                return false;
            // A refusal is logged under a native lock, so nothing may load then.
            Describe("");
            if (TraceRefusals(Marshal.GetFunctionPointerForDelegate(trace)) != 1)
                throw new InvalidOperationException("Unable to log unsupported calls.");
            return true;
        }

        private static void Log(string entry)
        {
            // Never unwind a managed exception through a reverse P/Invoke.
            try { Console.Error.WriteLine(Describe(entry)); }
            catch (Exception) { }
        }

        private static string Describe(string entry)
        {
            return "LIVE_REFUSED entry=" + entry + Environment.NewLine + new StackTrace(false);
        }

        /// Shows the notice of the session, between frames, as soon as the game takes it.
        internal static void Observe(Assembly gameplay)
        {
            if (shown || wait-- > 0)
                return;
            wait = FramesBetweenAttempts;
            try
            {
                shown = Show(gameplay);
            }
            catch (Exception error)
            {
                shown = ++failures == Attempts;
                if (failures == 1 || shown)
                    Console.Error.WriteLine("LIVE_REFUSED the notice is not shown: " + error.GetBaseException());
            }
        }

        // False while the game has no place for notifications or runs its tutorial.
        private static bool Show(Assembly gameplay)
        {
            const BindingFlags statics = BindingFlags.Static | BindingFlags.Public | BindingFlags.DeclaredOnly;
            // The property names the assembly of the interface.
            var ui = gameplay.GetType("Sims3.Gameplay.UI.Responder", true)
                .GetProperty("OptionsModel").PropertyType.Assembly;
            var notification = ui.GetType("Sims3.UI.StyledNotification", true);
            var format = notification.GetNestedType("Format");
            var style = notification.GetNestedType("NotificationStyle");
            var show = notification.GetMethod("Show", statics, null, new[] { format }, null);
            if (show == null)
                throw new MissingMethodException(notification.FullName, "Show");
            object text = Activator.CreateInstance(format, Text(Locale(notification)), Enum.Parse(style, "kSystemMessage"));
            return show.Invoke(null, new[] { text }) != null;
        }

        // The interface and the scripts share the assembly that holds the texts.
        private static string Locale(Type notification)
        {
            var id = notification.GetNestedType("Format").GetField("mObject1").FieldType;
            var table = id.Assembly.GetType("Sims3.SimIFace.StringTable", true);
            return (string)table.GetMethod("GetLocale", Type.EmptyTypes).Invoke(null, null);
        }

        internal static string Text(string locale)
        {
            return locale != null && locale.StartsWith("ru", StringComparison.OrdinalIgnoreCase) ? Russian : English;
        }
    }
}
