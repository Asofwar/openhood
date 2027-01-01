using System;
using System.Collections.Generic;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay;
using Sims3.Gameplay.Actors;
using Sims3.Gameplay.CAS;
using Sims3.Gameplay.Core;
using Sims3.Gameplay.Services;
using Sims3.Gameplay.Utilities;

public static class LiveStateTests
{
    private const BindingFlags Static = BindingFlags.Static | BindingFlags.NonPublic;
    private const BindingFlags Instance = BindingFlags.Instance | BindingFlags.NonPublic;
    private static readonly Assembly Fixture = typeof(LiveStateTests).Assembly;
    private static readonly Household Saved = new Household { Name = "Saved" };
    private static readonly Sim Dog = new Sim(0x880F00E0844075D0, "Dog", Saved);

    public static int Main()
    {
        SimClockUtils.Activate();
        Reset();
        VerifyTrace();
        VerifyTraceSurvivesFailures();
        VerifyMeasurement();
        VerifyLiveSession();
        VerifyNewGame();
        VerifyFrameDriver();
        VerifyBuildAndBuy();
        VerifyStandingPause();
        VerifyPlayObstacle();
        return 0;
    }

    private static void Reset()
    {
        PlumbBob.SelectedActor = Dog;
        GameStates.Main = GameState.InWorld;
        GameStates.Sub = InWorldState.SubState.LiveMode;
        GameStates.NextInWorldStateId = InWorldState.SubState.None;
        ServiceSituation.LeavingToFamilySelection = ServiceSituation.FamilySelectionReason.NoGo;
        Sims3.Gameplay.Services.Services.AllServices.Clear();
        Dog.HasBeenDestroyed = false;
        Dog.SimDescription.IsNeverSelectable = false;
        SimClock.Counter = 0;
        speed = 3;
    }

    private static void VerifyTrace()
    {
        var log = new List<string>();
        object state = NewState(log);
        Observe(state, 0);
        Require(log.Count == 1 && log[0].Contains("actor 880F00E0844075D0 Dog")
            && log[0].Contains("household Saved (saved, 2 members)") && log[0].Contains("InWorld/LiveMode"),
            "the first line names the start: " + string.Join("|", log.ToArray()));
        Require(log[0].EndsWith(", speed 3"), "the line names the speed: " + log[0]);
        for (int step = 1; step < 5; ++step)
        {
            speed = step % 3 + 1;
            Observe(state, step);
        }
        Require(log.Count == 1, "an unchanged session adds no line");

        // The game over of the social worker clears the selection.
        speed = 1;
        Sims3.Gameplay.Services.Services.AllServices.Add(new Service("GrimReaper", null));
        Sims3.Gameplay.Services.Services.AllServices.Add(new Service("SocialWorkerChildProtection", Saved.LotHome));
        PlumbBob.SelectedActor = null;
        Observe(state, 91712);
        Require(log.Count == 2 && log[1].StartsWith("LIVE_STATE tick=91712 ")
            && log[1].Contains("from actor 880F00E0844075D0 Dog, household Saved (saved, 2 members), state InWorld/LiveMode, speed 2 to")
            && log[1].Contains("to actor none, household none, state InWorld/LiveMode, speed 1; reason")
            && log[1].Contains("SocialWorkerChildProtection is assigned to the saved home lot")
            && !log[1].Contains("GrimReaper"), "a lost household names its service: " + log[1]);

        // The label of the old actor was taken while the Sim still existed.
        Reset();
        Observe(state, 91722);
        Dog.HasBeenDestroyed = true;
        Dog.SimDescription.IsNeverSelectable = true;
        var other = new Household { Name = "Other" };
        PlumbBob.SelectedActor = new Sim(0x21, "Stranger", other);
        Observe(state, 91732);
        Require(log.Count == 4 && log[3].Contains("household Other (not the saved one")
            && log[3].Contains("the previous actor is destroyed")
            && log[3].Contains("the previous actor can no longer be selected"), "name another household: " + log[3]);

        ServiceSituation.LeavingToFamilySelection = ServiceSituation.FamilySelectionReason.Reaper;
        GameStates.Sub = InWorldState.SubState.None;
        GameStates.NextInWorldStateId = InWorldState.SubState.PlayFlow;
        Observe(state, 91742);
        Require(log.Count == 5 && log[4].Contains("state InWorld/None, next PlayFlow")
            && log[4].Contains("the game leaves for family selection: Reaper"), "name the next sub state: " + log[4]);
        GameStates.Main = GameState.ToMainMenu;
        Observe(state, 91752);
        Require(log.Count == 6 && log[5].Contains("state ToMainMenu"), "name the main state: " + log[5]);
        Reset();
    }

    private static void VerifyPlayObstacle()
    {
        Reset();
        object state = NewState(new List<string>());
        var read = state.GetType().GetMethod("PlayObstacle", Instance);
        Func<long> obstacle = () => (long)read.Invoke(state, null);
        Require(obstacle() == 0, "a household is played");
        Sims3.UI.LoadingScreenController.Instance = new Sims3.UI.LoadingScreenController();
        Require(obstacle() == 1, "a world loads");
        Sims3.UI.LoadingScreenController.Instance = null;
        Sims3.UI.GameEntry.MiniLoad.Loading = true;
        Require(obstacle() == 1, "a chosen household loads");
        PlumbBob.SelectedActor = null;
        Require(obstacle() == 1, "a loading screen comes first");
        Sims3.UI.GameEntry.MiniLoad.Loading = false;
        Require(obstacle() == 2, "no household is active");
        Reset();
        Require(obstacle() == 0, "the household is back");
    }

    private static void VerifyTraceSurvivesFailures()
    {
        var log = new List<string>();
        object state = NewState(log);
        Observe(state, 0);
        GameStates.Fail = true;
        Observe(state, 10);
        Observe(state, 20);
        GameStates.Fail = false;
        Require(log.Count == 2 && log[1].Contains("cannot be read") && log[1].Contains("state machine"),
            "a failed read is reported once and never ends the session: " + string.Join("|", log.ToArray()));
        Observe(state, 30);
        Require(log.Count == 2, "a recovered read of the same state adds nothing");
    }

    private static void VerifyMeasurement()
    {
        Register(true);
        Require(!KeepsPlaying(), "a failed script ends the startup");
        Require(Prepare() == 112500, "prepare the measurement");
        Require(KeepsPlaying(), "a failed script does not end the session");
        Require(BootTrace.AdvanceSavedFrame(-1) == 10 && BootTrace.LiveSessionEnded() == 0, "measure a frame");
        nextFrame = () => { PlumbBob.SelectedActor = null; };
        string error = Failure(() => BootTrace.AdvanceSavedFrame(-1));
        Require(error.Contains("the saved household is not active") && !error.Contains("scene is not ready")
            && error.Contains("before: actor 880F00E0844075D0 Dog, household Saved")
            && error.Contains("now: actor none, household none, state InWorld/LiveMode"),
            "the measurement names the household: " + error);
        Require(Failure(() => BootTrace.AdvanceSavedFrame(-1)).Contains("invalidated"), "it stays invalid");
        Finish();

        Register(true);
        Prepare();
        BootTrace.AdvanceSavedFrame(-1);
        nextFrame = () => { ready = false; };
        error = Failure(() => BootTrace.AdvanceSavedFrame(-1));
        Require(error.Contains("the scene is not ready") && !error.Contains("household is not active"),
            "the measurement names the scene: " + error);
        Finish();
    }

    private static void VerifyLiveSession()
    {
        Register(false);
        Prepare();
        Require(BootTrace.AdvanceSavedFrame(-1) == 10, "advance the live session");

        // Without a household the game still runs its own dialog.
        nextFrame = () => { PlumbBob.SelectedActor = null; };
        Require(BootTrace.AdvanceSavedFrame(-1) == 20 && BootTrace.LiveSessionEnded() == 0,
            "a lost household does not end a live session");
        Require(BootTrace.AdvanceSavedFrame(-1) == 30 && BootTrace.LiveSessionEnded() == 0, "and later frames run");

        // Its family selection resets the calendar and is not supported here.
        nextFrame = () =>
        {
            GameStates.Sub = InWorldState.SubState.PlayFlow;
            SimClock.Counter = 0;
            SimClock.TicksAdvanced += 7;
        };
        Require(BootTrace.AdvanceSavedFrame(-1) == 30 && BootTrace.LiveSessionEnded() == 1,
            "another game state ends the session in order with its last tick");
        int before = frames;
        Require(BootTrace.AdvanceSavedFrame(-1) == 30 && frames == before, "an ended session runs no frame");
        Finish();
        SimClock.TicksAdvanced = 0;

        // A failure of the host stays a failure while the game is in live mode.
        Register(false);
        Prepare();
        nextFrame = () => { throw new InvalidOperationException("unsupported live operation"); };
        Require(Failure(() => BootTrace.AdvanceSavedFrame(-1)).Contains("unsupported live operation"), "keep refusals");
        nextFrame = () => { SimClock.Counter = -5; };
        Require(Failure(() => BootTrace.AdvanceSavedFrame(-1)).Contains("clock changed"), "keep the clock check");
        Finish();
    }

    // A new game starts paused in the choice of a household and plays on with the chosen one.
    private static void VerifyNewGame()
    {
        Require(Refused(() => RegisterDriver(true, null)), "nothing to measure without a household");
        RegisterDriver(false, null);
        PlumbBob.SelectedActor = null;
        GameStates.Sub = InWorldState.SubState.PlayFlow;
        Prepare();
        Require(Gameflow.CurrentGameSpeed == Sims3.SimIFace.Gameflow.GameSpeed.Pause, "the choice stays paused");
        Finish();

        // A save without a played home opens in the town editor, or in the live mode with its household.
        foreach (bool live in new[] { false, true })
        {
            RegisterDriver(false, null);
            GameStates.Sub = live ? InWorldState.SubState.LiveMode : InWorldState.SubState.EditTown;
            Prepare();
            Require(Gameflow.CurrentGameSpeed == (live ? Sims3.SimIFace.Gameflow.GameSpeed.Normal
                : Sims3.SimIFace.Gameflow.GameSpeed.Pause), "only the live mode starts the clock, live " + live);
            Finish();
        }

        Register(false, null);
        PlumbBob.SelectedActor = null;
        GameStates.Sub = InWorldState.SubState.PlayFlow;
        Prepare();
        Require(BootTrace.AdvanceSavedFrame(-1) == 10 && BootTrace.LiveSessionEnded() == 0, "the choice is played");
        nextFrame = () =>
        {
            PlumbBob.SelectedActor = Dog;
            GameStates.Sub = InWorldState.SubState.LiveMode;
        };
        Require(BootTrace.AdvanceSavedFrame(-1) == 20 && BootTrace.LiveSessionEnded() == 0, "and the chosen household too");
        Finish();

        var log = new List<string>();
        object state = NewState(log, null);
        PlumbBob.SelectedActor = null;
        GameStates.Sub = InWorldState.SubState.PlayFlow;
        Observe(state, 0);
        PlumbBob.SelectedActor = Dog;
        GameStates.Sub = InWorldState.SubState.LiveMode;
        Observe(state, 5);
        Require(log.Count == 2 && log[0].Contains("household none, state InWorld/PlayFlow")
            && log[1].Contains("household Saved (2 members), state InWorld/LiveMode") && !log[1].Contains("unreadable"),
            "no saved household is named: " + string.Join("; ", log.ToArray()));
        Reset();
    }

    private static bool Refused(Action operation)
    {
        try { operation(); }
        catch (TargetInvocationException) { return true; }
        return false;
    }

    // The frame driver itself, with only its native scheduler step replaced.
    private static void VerifyFrameDriver()
    {
        // The game leaves during the step: no clock check and no frame follow.
        object driver = RegisterDriver(false);
        Prepare();
        int steps = 0;
        SetSchedule(driver, () =>
        {
            ++steps;
            GameStates.Sub = InWorldState.SubState.PlayFlow;
            return 1;
        });
        Require(BootTrace.AdvanceSavedFrame(-1) == 0 && BootTrace.LiveSessionEnded() == 1 && steps == 1,
            "a game that leaves during a step ends the session in order");
        Finish();

        // The game has already left: the step does not run.
        driver = RegisterDriver(false);
        Prepare();
        SetSchedule(driver, () => { throw new InvalidOperationException("the scheduler ran"); });
        GameStates.Sub = InWorldState.SubState.PlayFlow;
        Require(BootTrace.AdvanceSavedFrame(-1) == 0 && BootTrace.LiveSessionEnded() == 1,
            "a game that left between steps ends the session in order");
        Finish();

        // A measurement never tolerates that.
        driver = RegisterDriver(true);
        Prepare();
        GameStates.Sub = InWorldState.SubState.PlayFlow;
        string error = Failure(() => BootTrace.AdvanceSavedFrame(-1));
        Require(error.Contains("left the original live state") && error.Contains("now: actor")
            && error.Contains("InWorld/PlayFlow"), "the measurement names the state: " + error);
        Finish();
    }

    // The player goes through the editor modes and returns; the same session
    // goes on. Every other state ends it by name.
    private static void VerifyBuildAndBuy()
    {
        Register(false);
        Prepare();
        long ticks = 0;
        Action<InWorldState.SubState, InWorldState.SubState> enter = (sub, next) =>
        {
            nextFrame = () =>
            {
                GameStates.Sub = sub;
                GameStates.NextInWorldStateId = next;
                if (sub != InWorldState.SubState.LiveMode)
                    SimClock.Counter -= 10;
            };
        };
        foreach (var editor in Editors)
        {
            enter(InWorldState.SubState.None, editor);
            Require(BootTrace.AdvanceSavedFrame(-1) == ticks && BootTrace.LiveSessionEnded() == 0,
                "wait between the sub states for " + editor);
            for (int step = 0; step < 3; ++step)
            {
                enter(editor, editor);
                Require(BootTrace.AdvanceSavedFrame(-1) == ticks && BootTrace.LiveSessionEnded() == 0,
                    "stay in " + editor + " while the clock stands");
            }
        }
        enter(InWorldState.SubState.None, InWorldState.SubState.LiveMode);
        BootTrace.AdvanceSavedFrame(-1);
        enter(InWorldState.SubState.LiveMode, InWorldState.SubState.LiveMode);
        Require(BootTrace.AdvanceSavedFrame(-1) == 10 && BootTrace.LiveSessionEnded() == 0,
            "return to the same live session");
        Finish();

        foreach (InWorldState.SubState sub in Enum.GetValues(typeof(InWorldState.SubState)))
        {
            if (sub == InWorldState.SubState.LiveMode || Array.IndexOf(Editors, sub) >= 0)
                continue;
            foreach (bool between in new[] { false, true })
            {
                Register(false);
                Prepare();
                enter(between ? InWorldState.SubState.None : sub, sub);
                Require(BootTrace.AdvanceSavedFrame(-1) == 0 && BootTrace.LiveSessionEnded() == 1,
                    sub + " ends the session");
                Finish();
            }
        }
        Register(false);
        Prepare();
        nextFrame = () =>
        {
            GameStates.Main = GameState.ToMainMenu;
            GameStates.Sub = InWorldState.SubState.None;
            GameStates.NextInWorldStateId = InWorldState.SubState.BuildMode;
        };
        BootTrace.AdvanceSavedFrame(-1);
        Require(BootTrace.LiveSessionEnded() == 1, "the main menu ends the session");
        Finish();

        // Only the way to the menu opens it. A game that quits must not come back.
        foreach (var way in new Dictionary<GameState, long>
        {
            { GameState.LeaveInWorld, 1 }, { GameState.MainMenu, 1 },
            { GameState.InWorldToQuit, 0 }, { GameState.Quit, 0 }
        })
        {
            Register(false);
            Prepare();
            Require(BootTrace.LiveSessionLeavesForMenu() == 0, "a running game goes nowhere");
            var state = way.Key;
            nextFrame = () =>
            {
                GameStates.Main = state;
                GameStates.Sub = InWorldState.SubState.None;
            };
            BootTrace.AdvanceSavedFrame(-1);
            Require(BootTrace.LiveSessionEnded() == 1 && BootTrace.LiveSessionLeavesForMenu() == way.Value,
                "the way of " + state);
            Finish();
        }

        // The frame driver runs its step in an editor mode. A measurement does not.
        foreach (var editor in Editors)
        {
            object driver = RegisterDriver(false);
            Prepare();
            GameStates.Sub = editor;
            SetSchedule(driver, () => { throw new InvalidOperationException("the scheduler ran"); });
            Require(Failure(() => BootTrace.AdvanceSavedFrame(-1)).Contains("the scheduler ran")
                && BootTrace.LiveSessionEnded() == 0, "a live session schedules " + editor);
            Finish();
            driver = RegisterDriver(true);
            Prepare();
            GameStates.Sub = editor;
            SetSchedule(driver, () => { throw new InvalidOperationException("the scheduler ran"); });
            string error = Failure(() => BootTrace.AdvanceSavedFrame(-1));
            Require(error.Contains("left the original live state") && error.Contains("InWorld/" + editor),
                "a measurement names the editor mode: " + error);
            Finish();
        }
    }

    // From live mode or the town into each form of Create a Sim, and back.
    private static readonly InWorldState.SubState[] Editors =
    {
        InWorldState.SubState.BuildMode, InWorldState.SubState.BuyMode, InWorldState.SubState.BlueprintMode,
        InWorldState.SubState.EditTown, InWorldState.SubState.CASFullMode, InWorldState.SubState.CASDresserMode,
        InWorldState.SubState.CASMirrorMode, InWorldState.SubState.CASTattooMode, InWorldState.SubState.CASStylistMode,
        InWorldState.SubState.CASTackMode, InWorldState.SubState.CASCollarMode, InWorldState.SubState.CASSurgeryFaceMode,
        InWorldState.SubState.CASSurgeryBodyMode, InWorldState.SubState.CASMermaidMode, InWorldState.SubState.CABotMode,
        InWorldState.SubState.CABEditMode
    };

    private static void VerifyStandingPause()
    {
        var log = new List<string>();
        object state = NewState(log);
        Observe(state, 0);
        // The player's own pause has no dialog.
        speed = 0;
        for (int step = 0; step < 5; ++step)
            Observe(state, 10);
        Require(log.Count == 2 && log[1] == "LIVE_STATE tick=10 the session stands paused at speed level 0"
            + " since tick 10, household Saved (saved, 2 members), no open dialog",
            "name a pause once: " + string.Join("|", log.ToArray()));
        speed = 1;
        PlumbBob.SelectedActor = null;
        Observe(state, 20);
        Require(log.Count == 3, "a running session without a household is not standing");

        // A dialog of the game holds the simulator.
        var dialog = new Sims3.UI.OpportunityDialog();
        dialog.StartModal();
        new Sims3.UI.PlainWindow().Listen();
        speed = 0;
        Observe(state, 30);
        Observe(state, 30);
        Require(log.Count == 4 && log[3].StartsWith("LIVE_STATE tick=30 ")
            && log[3].EndsWith("household none, open dialogs: OpportunityDialog"), "name the dialog: " + log[3]);
        // Another dialog takes its place without the clock running between.
        dialog.StopModal();
        ObserveLong(state, 30);
        Require(log.Count == 4, "a closed dialog alone adds no line");
        var second = new Sims3.UI.MessageDialog();
        second.StartModal();
        ObserveLong(state, 30);
        Require(log.Count == 5 && log[4] == "LIVE_STATE tick=30 the same pause now has open dialogs: MessageDialog",
            "name the later dialog once: " + string.Join("|", log.ToArray()));
        second.StopModal();
        speed = 1;
        Observe(state, 40);
        speed = 0;
        Observe(state, 50);
        Require(log.Count == 6 && log[5].EndsWith("no open dialog"), "and again after it ran: " + log[5]);
        Reset();
    }

    private static void ObserveLong(object state, long ticks)
    {
        for (int step = 0; step < 200; ++step)
            Observe(state, ticks);
    }

    private static object RegisterDriver(bool profile)
    {
        return RegisterDriver(profile, Saved);
    }

    private static object RegisterDriver(bool profile, Household household)
    {
        Reset();
        return Workload.GetMethod("RegisterLive", Static).Invoke(null, new object[]
        {
            Fixture, Fixture, household, 7UL, new Func<bool>(() => true), new Action(() => { }), profile
        });
    }

    private static void SetSchedule(object driver, Func<int> step)
    {
        driver.GetType().GetField("schedule", Instance).SetValue(driver, step);
    }

    private static long speed;
    private static int frames;
    private static bool ready;
    private static Action nextFrame;

    private static Type Workload
    {
        get { return typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileWorkload", true); }
    }

    // The scheduler and the renderer are native, so a fixture frame replaces both.
    private static void Register(bool profile)
    {
        Register(profile, Saved);
    }

    private static void Register(bool profile, Household household)
    {
        Reset();
        ready = true;
        frames = 0;
        nextFrame = null;
        Workload.GetMethod("Register", Static).Invoke(null, new object[]
        {
            Fixture, household, new Func<bool>(() => ready), new Action(() => { }), new Action(() =>
            {
                ++frames;
                SimClock.Counter += 10;
                var change = nextFrame;
                nextFrame = null;
                if (change != null)
                    change();
            })
        });
        var workload = Workload.GetField("installed", Static).GetValue(null);
        Workload.GetField("readSpeed", Instance).SetValue(workload, new Func<long>(() => speed));
        Workload.GetMethod("WatchState", Instance).Invoke(workload, new object[] { new Action<string>(line => { }) });
        if (!profile)
            Workload.GetField("changeSpeed", Instance).SetValue(workload, new Action<int>(speed => { }));
    }

    private static bool KeepsPlaying()
    {
        return (bool)typeof(BootTrace).Assembly.GetType("OpenHood.Compat.ManagedTaskBridge", true)
            .GetField("keepPlaying", Static).GetValue(null);
    }

    private static long Prepare()
    {
        return (long)Workload.GetMethod("Prepare", Static).Invoke(null, null);
    }

    private static void Finish()
    {
        Workload.GetMethod("Finish", Static).Invoke(null, null);
        Reset();
    }

    private static object NewState(List<string> log)
    {
        return NewState(log, Saved);
    }

    private static object NewState(List<string> log, Household household)
    {
        return Activator.CreateInstance(typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveState", true),
            Instance, null, new object[] { Fixture, household, new Func<long>(() => speed), new Action<string>(log.Add) }, null);
    }

    private static void Observe(object state, long ticks)
    {
        state.GetType().GetMethod("Observe", Instance).Invoke(state, new object[] { ticks });
    }

    private static string Failure(Action operation)
    {
        try
        {
            operation();
        }
        catch (InvalidOperationException error)
        {
            return error.Message;
        }
        throw new InvalidOperationException("The operation was accepted.");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}

// The part of the original UI that knows which windows have handlers.
namespace Sims3.UI
{
    public abstract class UIEventHandlerGlueBase
    {
        protected List<Delegate> mEventHandlers = new List<Delegate>();
    }

    public sealed class UIEventHandlerGlue : UIEventHandlerGlueBase
    {
        public UIEventHandlerGlue(Delegate handler) { mEventHandlers.Add(handler); }
    }

    public static class UIManager
    {
        private sealed class WindowEventData
        {
            public readonly Dictionary<uint, UIEventHandlerGlueBase> EventTypesAndCallbacks
                = new Dictionary<uint, UIEventHandlerGlueBase>();
        }

        private static Dictionary<uint, WindowEventData> mEventRegistry = new Dictionary<uint, WindowEventData>();

        public static void Register(uint window, Action handler)
        {
            var data = new WindowEventData();
            data.EventTypesAndCallbacks.Add(1, new UIEventHandlerGlue(new Action(() => { })));
            data.EventTypesAndCallbacks.Add(24, new UIEventHandlerGlue(handler));
            mEventRegistry.Add(window, data);
        }

        public static void Remove(uint window) { mEventRegistry.Remove(window); }
    }

    public abstract class ModalDialog
    {
        public void StartModal() { UIManager.Register(5, OnTriggerDown); }
        public void StopModal() { UIManager.Remove(5); }
        protected void OnTriggerDown() { }
    }

    public sealed class OpportunityDialog : ModalDialog { }
    public sealed class MessageDialog : ModalDialog { }

    public sealed class PlainWindow
    {
        public void Listen() { UIManager.Register(6, () => GetHashCode()); }
    }
}

namespace Sims3.UI
{
    public sealed class LoadingScreenController
    {
        public static LoadingScreenController Instance { get; set; }
    }
}

namespace Sims3.UI.GameEntry
{
    public static class MiniLoad
    {
        public static bool Loading { get; set; }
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
        public enum GameSpeed { Pause, Normal, Double, Triple, Skip }
    }
}

namespace Sims3.Gameplay
{
    public static class Gameflow
    {
        public enum SetGameSpeedContext { User = 2, Automation = 3 }
        public static SimIFace.Gameflow.GameSpeed CurrentGameSpeed { get; private set; }
        public static void SetGameSpeed(SimIFace.Gameflow.GameSpeed speed, SetGameSpeedContext context)
        {
            CurrentGameSpeed = speed;
        }
    }

    public enum GameState { Startup, ToMainMenu, MainMenu, ToInWorld, InWorld, LeaveInWorld, InWorldToQuit, Quit }

    public sealed class InWorldState
    {
        public enum SubState
        {
            LiveMode, BuildMode, BuyMode, CASFullMode, CASDresserMode, CASMirrorMode, CASTattooMode, CASStylistMode,
            CASTackMode, CASCollarMode, CASSurgeryFaceMode, CASSurgeryBodyMode, ShoppingMode, CareerSelectionMode,
            EditTown, PlayFlow, BlueprintMode, CASMermaidMode, CABotMode, CABEditMode, None = 21
        }
    }

    public sealed class InWorldSubState
    {
        public int StateId { get; set; }
    }

    public sealed class StateMachine
    {
        public int CurStateId
        {
            get
            {
                if (GameStates.Fail)
                    throw new InvalidOperationException("state machine");
                return (int)GameStates.Main;
            }
        }
    }

    public sealed class GameStates
    {
        private static GameStates sSingleton = new GameStates();
        private StateMachine mStateMachine = new StateMachine();

        public static bool Fail;
        public static GameState Main;
        public static InWorldState.SubState Sub;
        public static InWorldState.SubState NextInWorldStateId { get; set; }

        public static bool IsLiveState
        {
            get { return Main == GameState.InWorld && Sub == InWorldState.SubState.LiveMode; }
        }

        public static InWorldSubState GetInWorldSubState()
        {
            sSingleton.mStateMachine.CurStateId.ToString();
            return Main == GameState.InWorld && Sub != InWorldState.SubState.None
                ? new InWorldSubState { StateId = (int)Sub } : null;
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public sealed class Lot { }

    public static class PlumbBob
    {
        public static Sim SelectedActor { get; set; }
    }
}

namespace Sims3.Gameplay.Actors
{
    public sealed class Sim
    {
        public Sim(ulong id, string name, Household household)
        {
            ObjectId = new SimIFace.ObjectGuid { mValue = id };
            Name = name;
            Household = household;
            SimDescription = new SimDescription();
        }

        public SimIFace.ObjectGuid ObjectId { get; private set; }
        public string Name { get; private set; }
        public Household Household { get; private set; }
        public SimDescription SimDescription { get; private set; }
        public bool HasBeenDestroyed { get; set; }
    }
}

namespace Sims3.Gameplay.CAS
{
    public sealed class SimDescription
    {
        public enum DeathType { None, Meteor }
        public DeathType DeathStyle { get; set; }
        public bool IsNeverSelectable { get; set; }
    }

    public sealed class Household
    {
        private readonly Lot home = new Lot();
        public static Household ActiveHousehold
        {
            get { return PlumbBob.SelectedActor == null ? null : PlumbBob.SelectedActor.Household; }
        }
        public string Name { get; set; }
        public int NumMembers { get { return 2; } }
        public Lot LotHome { get { return home; } }
    }
}

namespace Sims3.Gameplay.Services
{
    public sealed class Service
    {
        private readonly Lot assigned;
        public Service(string type, Lot assigned) { ServiceType = type; this.assigned = assigned; }
        public string ServiceType { get; private set; }
        public bool IsAnySimAssignedToLot(Lot lot) { return assigned != null && ReferenceEquals(lot, assigned); }
    }

    public static class Services
    {
        public static readonly List<Service> All = new List<Service>();
        public static List<Service> AllServices { get { return All; } }
    }

    public static class ServiceSituation
    {
        public enum FamilySelectionReason { NoGo = 1, SocialWorker, Reaper }
        public static FamilySelectionReason LeavingToFamilySelection { get; set; }
    }
}

namespace Sims3.Gameplay.Utilities
{
    public enum TimeUnit { Hours = 2 }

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
        public static long ConvertToTicks(float interval, TimeUnit unit) { return (long)(interval * 2250); }
    }
}

namespace Sims3.SimIFace
{
    public static class LoadSaveManager
    {
        public static System.IDisposable GetCurrentSaveGameInfo() { return null; }
    }
}
