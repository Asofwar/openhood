using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Forwards native window events to the script's UI event entry point.</summary>
    internal static class UiEventBridge
    {
        private const string UiManagerType = "Sims3.UI.UIManager";
        private const string EntryPoint = "ProcessEventCallback";
        private static readonly UiEventSink sink = Dispatch;
        private static MethodInfo processEvent;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int UiEventSink(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI event bridge.");
        }

        /// <summary>
        /// Calls <c>UIManager.ProcessEventCallback</c> as TS3W's event post does: the float
        /// arguments carry the window area for message 0xF and are zero otherwise, the result
        /// starts false and the text is null. A script fault is
        /// reported and the event is treated as unhandled, as the native host continues.
        /// </summary>
        private static int Dispatch(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom)
        {
            try
            {
                MethodInfo method = processEvent ?? (processEvent = Find());
                var arguments = new object[]
                {
                    window, type, source, destination, arg1, arg2, arg3,
                    left, top, right, bottom, false, null
                };
                object handled = method.Invoke(null, arguments);
                return handled is bool && (bool)handled ? 1 : 0;
            }
            catch (TargetInvocationException error)
            {
                Report(type, source, error.InnerException ?? error);
                return 0;
            }
            catch (Exception error)
            {
                Report(type, source, error);
                return 0;
            }
        }

        internal static MethodInfo Find()
        {
            foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type manager = assembly.GetType(UiManagerType, false);
                if (manager == null)
                    continue;
                MethodInfo method = manager.GetMethod(EntryPoint,
                    BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
                if (method != null && method.ReturnType == typeof(bool)
                    && method.GetParameters().Length == 13)
                    return method;
            }
            throw new MissingMethodException(UiManagerType, EntryPoint);
        }

        private static void Report(uint type, uint source, Exception error)
        {
            while (error is TargetInvocationException && error.InnerException != null)
                error = error.InnerException;
            Console.Error.WriteLine("UI event 0x" + type.ToString("X8") + " for window " + source
                + " failed in script: " + error.GetType().FullName + ": " + error.Message
                + Environment.NewLine + error.StackTrace);
        }
    }
}
