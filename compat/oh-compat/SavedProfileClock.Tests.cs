using System;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.CAS;
using Sims3.Gameplay.Utilities;

public static class SavedProfileClockTests
{
    public static int Main()
    {
        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileClock", true);
        var begin = type.GetMethod("Begin", BindingFlags.Static | BindingFlags.NonPublic);
        var observe = type.GetMethod("ObserveElapsedTicks", BindingFlags.Instance | BindingFlags.NonPublic);
        var target = type.GetProperty("TargetTicks", BindingFlags.Instance | BindingFlags.NonPublic);
        var saved = new Household();
        bool ready = false;
        object[] args = { typeof(SavedProfileClockTests).Assembly, saved, new Func<bool>(() => ready) };

        Household.ActiveHousehold = saved;
        Rejects(() => begin.Invoke(null, args));
        ready = true;
        Household.ActiveHousehold = new Household();
        Rejects(() => begin.Invoke(null, args));
        Household.ActiveHousehold = saved;

        SimClock.StartTicks = 53000;
        SimClock.Counter = 124;
        SimClock.TicksAdvanced = 1000;
        object window = begin.Invoke(null, args);
        Require((long)target.GetValue(window, null) == 112500, "50 hours use the installed units");
        Require(Read(observe, window) == 0, "an unchanged paused clock contributes zero ticks");
        SimClock.Counter += 2250;
        Require(Read(observe, window) == 2250, "the saved offset does not count as elapsed time");
        SimClock.Counter += 110249;
        Require(Read(observe, window) == 112499, "the tick before the target is still below 50 hours");
        SimClock.Counter += 1;
        Require(Read(observe, window) == 112500, "the clock delta reaches 50 hours exactly");
        SimClock.Counter++;
        Require(Read(observe, window) == 112501, "report measured overshoot without rounding");

        window = begin.Invoke(null, args);
        SimClock.Counter--;
        Rejects(() => observe.Invoke(window, null));
        SimClock.Counter++;
        Rejects(() => observe.Invoke(window, null));

        window = begin.Invoke(null, args);
        SimClock.TicksAdvanced += 112500;
        Rejects(() => observe.Invoke(window, null));
        window = begin.Invoke(null, args);
        SimClock.StartTicks += 112500;
        Rejects(() => observe.Invoke(window, null));

        window = begin.Invoke(null, args);
        Household.ActiveHousehold = new Household();
        Rejects(() => observe.Invoke(window, null));
        Household.ActiveHousehold = saved;
        window = begin.Invoke(null, args);
        ready = false;
        Rejects(() => observe.Invoke(window, null));
        return 0;
    }

    private static long Read(MethodInfo observe, object window)
    {
        return (long)observe.Invoke(window, null);
    }

    private static void Rejects(Action operation)
    {
        try
        {
            operation();
        }
        catch (TargetInvocationException error)
        {
            if (error.InnerException is InvalidOperationException)
                return;
            throw;
        }
        throw new InvalidOperationException("An invalid saved profiling window was accepted.");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}

namespace Sims3.Gameplay.CAS
{
    public sealed class Household
    {
        public static Household ActiveHousehold { get; set; }
    }
}

namespace Sims3.Gameplay.Utilities
{
    public enum TimeUnit
    {
        Hours = 2
    }

    public static class SimClock
    {
        internal static long StartTicks { get; set; }
        public static long TicksAdvanced { get; set; }
        public static long Counter { get; set; }
        public static long CurrentTicks { get { return StartTicks + TicksAdvanced + Counter; } }

        public static long ConvertToTicks(float interval, TimeUnit unit)
        {
            if (unit != TimeUnit.Hours)
                throw new ArgumentOutOfRangeException("unit");
            return (long)(interval * 2250);
        }
    }
}
