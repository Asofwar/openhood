using System;
using System.Reflection;
using OpenHood.Compat;
using Sims3.UI;

public static class LiveRefusalsTests
{
    private static readonly Type Live = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveRefusals", true);

    public static int Main()
    {
        // Before the HUD exists the game takes no notification. The notice waits.
        Frames(200);
        Require(StyledNotification.Shown == 0 && StyledNotification.Asked > 1 && StyledNotification.Asked < 5,
            "the notice waits for the game without asking every frame");
        StyledNotification.Ready = true;
        Frames(1000);
        Require(StyledNotification.Shown == 1, "one notice for the session, not one for each refusal");
        Require(StyledNotification.Text.StartsWith("OpenHood: игра"), "the notice follows the language of the game");
        Require(StyledNotification.Text[10] == '\u0438', "the compiler reads the Russian text as UTF-8");

        Require(Text("en-us") == Text("de-de") && Text(null) == Text("en-us"), "English is the fallback");
        Require(Text("en-us") != Text("ru-ru"), "Russian has its own text");
        Console.WriteLine("Live refusal check passed.");
        return 0;
    }

    private static void Frames(int count)
    {
        for (int index = 0; index < count; ++index)
            Call("Observe", typeof(LiveRefusalsTests).Assembly);
    }

    private static string Text(string locale)
    {
        return (string)Call("Text", locale);
    }

    private static object Call(string name, object argument)
    {
        return Live.GetMethod(name, BindingFlags.Static | BindingFlags.NonPublic).Invoke(null, new[] { argument });
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
    }

    public static class StringTable
    {
        public static string GetLocale()
        {
            return "ru-ru";
        }
    }
}

namespace Sims3.UI
{
    public class OptionsModel
    {
    }

    public class StyledNotification
    {
        public static bool Ready;
        public static int Asked;
        public static int Shown;
        public static string Text;

        public enum NotificationStyle : uint
        {
            kSystemMessage = 1,
        }

        public struct Format
        {
            public string mText;
            public Sims3.SimIFace.ObjectGuid mObject1;

            public Format(string titleText, NotificationStyle style)
            {
                mText = titleText;
                mObject1 = new Sims3.SimIFace.ObjectGuid();
            }
        }

        public static StyledNotification Show(Format format)
        {
            ++Asked;
            if (!Ready)
                return null;
            ++Shown;
            Text = format.mText;
            return new StyledNotification();
        }
    }
}

namespace Sims3.Gameplay.UI
{
    public class Responder
    {
        public Sims3.UI.OptionsModel OptionsModel { get; set; }
    }
}
