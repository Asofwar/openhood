using System;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.CAS;
using Sims3.Gameplay.Utilities;
using Gameflow = Sims3.Gameplay.Gameflow;
using Speed = Sims3.SimIFace.Gameflow.GameSpeed;

public static class SavedProfileClockTests
{
    public static int Main()
    {
        var sample = typeof(ManagedTaskBridge).GetMethod("SecondsOfDay",
            BindingFlags.NonPublic | BindingFlags.Static);
        var at = (Func<long, float>)Delegate.CreateDelegate(typeof(Func<long, float>), sample);
        Require(at(54000L * 1000000 + 1) == 1.6f, "old calendar retains single-tick precision");
        Require(at(54000) == 0 && at(2250) == 3600, "midnight and one hour");
        Require(at(-1) == -1.6f, "signed native remainder");

        var bind = typeof(ManagedTaskBridge).GetMethod("BindCalendar", BindingFlags.NonPublic | BindingFlags.Static);
        var sampleCalendar = (Func<float?>)bind.Invoke(null, new object[] { typeof(SimClock) });
        Require(sampleCalendar() == null, "early frames have no calendar singleton");
        SimClockUtils.Activate();
        SimClock.StartTicks = 53900;
        SimClock.Counter = 25;
        SimClock.TicksAdvanced = 76;
        Require(sampleCalendar() == 1.6f, "frame samples all three managed clock components");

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
        VerifyWorkload(saved);
        VerifySelection();
        return 0;
    }

    private static void VerifySelection()
    {
        var workload = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileWorkload", true);
        var bind = workload.GetMethod("BindSelection", BindingFlags.Static | BindingFlags.NonPublic);
        var read = (Func<long>)bind.Invoke(null, new object[] { typeof(SavedProfileClockTests).Assembly });
        Require(read() == 0, "there is no default actor to focus");
        const ulong first = 0xf000000000000021;
        var selected = new Sims3.Gameplay.Actors.Sim(first);
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = selected;
        Require(unchecked((ulong)read()) == first && ReferenceEquals(selected, Sims3.Gameplay.Core.PlumbBob.SelectedActor),
            "read the full object ID without replacing the selection");
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = new Sims3.Gameplay.Actors.Sim(0x21);
        Require(read() == 0x21, "follow a new selection even when low bits coincide");
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = null;
        Require(read() == 0, "forget a vanished selection");
    }

    private static void VerifyWorkload(Household saved)
    {
        const BindingFlags PrivateStatic = BindingFlags.Static | BindingFlags.NonPublic;
        var fixture = typeof(SavedProfileClockTests).Assembly;
        var adapter = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileSpeed", true);
        var bind = adapter.GetMethod("Bind", PrivateStatic);
        var useFastSpeed = (Action)bind.Invoke(null, new object[] { fixture, fixture });
        Require(Sims3.Gameplay.Gameflow.Requests == 0, "binding does not change the original speed");
        var workloadType = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileWorkload", true);
        var register = workloadType.GetMethod("Register", PrivateStatic);
        var prepare = workloadType.GetMethod("Prepare", PrivateStatic);
        var run = workloadType.GetMethod("Run", PrivateStatic);
        var advance = workloadType.GetMethod("Advance", PrivateStatic);
        var finish = workloadType.GetMethod("Finish", PrivateStatic);
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => advance.Invoke(null, new object[] { -1 }));

        bool ready = false;
        int frames = 0;
        register.Invoke(null, new object[]
        {
            fixture,
            saved,
            new Func<bool>(() => ready),
            useFastSpeed,
            new Action(() =>
            {
                Require(Sims3.Gameplay.Gameflow.CurrentGameSpeed == Sims3.SimIFace.Gameflow.GameSpeed.Triple,
                    "set the simulation driver's speed before its first frame");
                ++frames;
                SimClock.Counter += 28126;
            })
        });
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => run.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 0 && frames == 0,
            "do not request speed before scene readiness");
        ready = true;
        Household.ActiveHousehold = new Household();
        Rejects(() => prepare.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 0, "do not request speed for a different household");
        Household.ActiveHousehold = saved;
        Sims3.Gameplay.Gameflow.Locked = true;
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => run.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 1 && frames == 0,
            "do not start the workload when the original game rejects the speed request");
        Sims3.Gameplay.Gameflow.Locked = false;
        Require((long)prepare.Invoke(null, null) == 112500, "prepare 50 game hours");
        Rejects(() => typeof(BootTrace).GetMethod("SelectedActorGuid").Invoke(null, null));
        Rejects(() => typeof(BootTrace).GetMethod("CurrentGameSpeed").Invoke(null, null));
        Rejects(() => advance.Invoke(null, new object[] { 1 }));
        Require(frames == 0, "keyboard changes cannot alter a measured run");
        Require(BootTrace.AdvanceSavedFrame(-1) == 28126 && frames == 1, "window advances one real frame");
        Require((long)run.Invoke(null, null) == 112504 && frames == 4,
            "finish only after completed frames reach the clock target");
        Rejects(() => run.Invoke(null, null));
        var bindControls = adapter.GetMethod("BindSpeed", PrivateStatic);
        var controls = (Action<int>)bindControls.Invoke(null, new object[] { fixture, fixture, "User" });
        foreach (int level in new[] { 1, 0, 2, 3 })
        {
            controls(level);
            Require((int)Sims3.Gameplay.Gameflow.CurrentGameSpeed == level, "use the requested game speed");
        }
        Require(Sims3.Gameplay.Gameflow.UserRequests == 4, "preserve the user speed context");
        VerifyManualSpeed(controls);

        controls(0);
        Gameflow.Locked = true;
        var registerLive = workloadType.GetMethod("RegisterLive", PrivateStatic);
        registerLive.Invoke(null, new object[]
        {
            fixture, fixture, saved, 1UL, new Func<bool>(() => ready), new Action(() => { }), false
        });
        prepare.Invoke(null, null);
        Require(Gameflow.LastUserRequest == Speed.Normal && Gameflow.CurrentGameSpeed == Speed.Pause,
            "a transition can keep the interactive window paused at startup");
        Require(BootTrace.CurrentGameSpeed() == 0, "report the pause the transition kept, not the request");
        Gameflow.Locked = false;
        controls(3);
        Require(BootTrace.CurrentGameSpeed() == 3, "report a speed the game accepted");
        finish.Invoke(null, null);

        register.Invoke(null, new object[]
        {
            fixture, saved, new Func<bool>(() => ready), new Action(() => controls(1)),
            new Action(() => { throw new InvalidOperationException("unsupported live operation"); })
        });
        prepare.Invoke(null, null);
        Rejects(() => advance.Invoke(null, new object[] { -1 }));
        finish.Invoke(null, null);
        Rejects(() => advance.Invoke(null, new object[] { -1 }));
    }

    private static void VerifyManualSpeed(Action<int> controls)
    {
        int requests = Gameflow.UserRequests;
        controls(0);
        Require(Gameflow.CurrentGameSpeed == Speed.Pause, "first zero pauses");

        // Only Gameflow knows which speed to resume, including a change made
        // by the scripts between window commands.
        Gameflow.UserResult = Speed.Double;
        controls(0);
        Require(Gameflow.LastUserRequest == Speed.Pause && Gameflow.CurrentGameSpeed == Speed.Double,
            "second zero passes Pause again and keeps the game's result");
        Gameflow.UserResult = null;

        Gameflow.Locked = true;
        controls(0);
        controls(3);
        Require(Gameflow.CurrentGameSpeed == Speed.Double && Gameflow.UserRequests == requests + 4,
            "leave locked commands to the game without forcing or retrying");
        Gameflow.Locked = false;
        controls(1);
        Require(Gameflow.CurrentGameSpeed == Speed.Normal && Gameflow.UserRequests == requests + 5,
            "the next input after unlocking still works");

        foreach (int invalid in new[] { -1, 4 })
        {
            try
            {
                controls(invalid);
                throw new InvalidOperationException("Invalid manual speed accepted.");
            }
            catch (ArgumentOutOfRangeException) { }
        }
        Require(Gameflow.UserRequests == requests + 5, "invalid commands never reach Gameflow");
        Gameflow.FailUserCommand = true;
        Rejects(() => controls(2));
        Gameflow.FailUserCommand = false;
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

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        public ulong mValue;
    }

    public class Gameflow
    {
        public enum GameSpeed
        {
            Pause = 0,
            Normal = 1,
            Double = 2,
            Triple = 3,
            Skip = 4
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public static class PlumbBob
    {
        public static Actors.Sim SelectedActor { get; set; }
    }
}

namespace Sims3.Gameplay.Actors
{
    public class ScriptObject
    {
        public SimIFace.ObjectGuid ObjectId { get; protected set; }
    }

    public sealed class Sim : ScriptObject
    {
        public Sim(ulong id) { ObjectId = new SimIFace.ObjectGuid { mValue = id }; }
    }
}

namespace Sims3.Gameplay
{
    public static class Gameflow
    {
        public enum SetGameSpeedContext
        {
            User = 2,
            Automation = 3
        }

        public static bool Locked { get; set; }
        public static int Requests { get; private set; }
        public static int UserRequests { get; private set; }
        public static Speed LastUserRequest { get; private set; }
        public static Speed? UserResult { get; set; }
        public static bool FailUserCommand { get; set; }
        public static SimIFace.Gameflow.GameSpeed CurrentGameSpeed { get; private set; }

        public static void SetGameSpeed(SimIFace.Gameflow.GameSpeed speed, SetGameSpeedContext context)
        {
            if (context == SetGameSpeedContext.User)
            {
                ++UserRequests;
                LastUserRequest = speed;
                if (FailUserCommand)
                    throw new InvalidOperationException("The original speed handler failed.");
                if (!Locked)
                    CurrentGameSpeed = UserResult ?? speed;
                return;
            }
            if (context != SetGameSpeedContext.Automation || speed != SimIFace.Gameflow.GameSpeed.Triple)
                throw new InvalidOperationException("Expected a sustained profile speed in Automation context.");
            ++Requests;
            if (!Locked)
                CurrentGameSpeed = speed;
        }

        public static void SetGameSpeed(SimIFace.Gameflow.GameSpeed speed, bool force)
        {
            throw new InvalidOperationException("The workload should use the public context-based overload.");
        }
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

    public sealed class SimClockUtils
    {
        private static SimClockUtils sSingleton;
        public static void Activate() { if (sSingleton == null) sSingleton = new SimClockUtils(); }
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

namespace Sims3.Gameplay
{
    public static class GameStates
    {
        public static bool IsLiveState { get { return true; } }
        public static object GetInWorldSubState() { return null; }
    }
}
