using System;
using System.Reflection;

namespace OpenHood.Compat
{
    // Sample from the simulation driver at quiescent frame boundaries in a live save.
    internal sealed class SavedProfileClock
    {
        private const string Utilities = "Sims3.Gameplay.Utilities.";
        private const float TargetHours = 50;
        private const BindingFlags StaticProperty =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        private readonly Func<bool> sceneReady;
        private readonly object savedHousehold;
        private readonly PropertyInfo activeHousehold;
        private readonly Func<long> currentTicks;
        private readonly Func<long> startTicks;
        private readonly Func<long> advancedTicks;
        private readonly long calendarStart;
        private readonly long calendarAdjustment;
        private readonly long first;
        private long last;
        private bool invalid;
        private Func<string> describe;
        private bool interactive;

        private SavedProfileClock(Assembly gameplay, object savedHousehold, Func<bool> sceneReady)
        {
            if (gameplay == null)
                throw new ArgumentNullException("gameplay");
            if (sceneReady == null)
                throw new ArgumentNullException("sceneReady");
            var householdType = gameplay.GetType("Sims3.Gameplay.CAS.Household", true);
            // A game without a played home has no household to keep, so only its scene is checked.
            if (savedHousehold != null && !householdType.IsInstanceOfType(savedHousehold))
                throw new ArgumentException("Expected the exact restored household object.", "savedHousehold");

            this.savedHousehold = savedHousehold;
            this.sceneReady = sceneReady;
            activeHousehold = householdType.GetProperty("ActiveHousehold", StaticProperty, null,
                householdType, Type.EmptyTypes, null);
            if (activeHousehold == null)
                throw new MissingMemberException(householdType.FullName, "ActiveHousehold");
            RequireLiveSave();

            var clock = gameplay.GetType(Utilities + "SimClock", true);
            currentTicks = BindClockGetter(clock, "CurrentTicks");
            startTicks = BindClockGetter(clock, "StartTicks");
            advancedTicks = BindClockGetter(clock, "TicksAdvanced");
            var timeUnit = gameplay.GetType(Utilities + "TimeUnit", true);
            var convert = clock.GetMethod("ConvertToTicks", StaticProperty, null,
                new[] { typeof(float), timeUnit }, null);
            if (convert == null || convert.ReturnType != typeof(long))
                throw new MissingMethodException(clock.FullName, "ConvertToTicks");
            var hours = Enum.Parse(timeUnit, "Hours");
            TargetTicks = (long)convert.Invoke(null, new[] { (object)TargetHours, hours });
            if (TargetTicks <= 0)
                throw new InvalidOperationException("SimClock returned an invalid 50-hour interval.");

            calendarStart = startTicks();
            calendarAdjustment = advancedTicks();
            first = last = currentTicks();
        }

        // The caller supplies scene readiness from the saved-world lifecycle. A restored
        // graph can expose an active household before its scene is ready for simulation.
        internal static SavedProfileClock Begin(Assembly gameplay, object savedHousehold, Func<bool> sceneReady)
        {
            return new SavedProfileClock(gameplay, savedHousehold, sceneReady);
        }

        internal long TargetTicks { get; private set; }

        // An interactive session keeps its clock when the game takes the
        // household away. A measurement ends there and describes the state.
        internal void Follow(bool interactive, Func<string> describe)
        {
            this.interactive = interactive;
            this.describe = describe;
        }

        // The game's own clock at the last observation.
        internal long CurrentTicks
        {
            get { return last; }
        }

        // The last observed value, for a session whose game has left the scene.
        internal long LastElapsedTicks
        {
            get { return last - first; }
        }

        internal long ObserveElapsedTicks()
        {
            if (invalid)
                throw new InvalidOperationException("The saved profile window was invalidated.");

            try
            {
                if (!interactive)
                    RequireLiveSave();
                long current = currentTicks();
                if (startTicks() != calendarStart || advancedTicks() != calendarAdjustment || current < last)
                    throw new InvalidOperationException("The simulation clock changed outside normal progression.");
                long elapsed = checked(current - first);
                last = current;
                return elapsed;
            }
            catch
            {
                invalid = true;
                throw;
            }
        }

        private void RequireLiveSave()
        {
            bool ready = sceneReady();
            bool active = savedHousehold == null
                || ReferenceEquals(activeHousehold.GetValue(null, null), savedHousehold);
            if (ready && active)
                return;
            string failed = ready ? "the saved household is not active"
                : active ? "the scene is not ready"
                : "the scene is not ready and the saved household is not active";
            throw new InvalidOperationException("The saved session cannot be measured: " + failed
                + (describe == null ? "." : "; " + describe()));
        }

        private static Func<long> BindClockGetter(Type clock, string name)
        {
            var property = clock.GetProperty(name, StaticProperty, null, typeof(long), Type.EmptyTypes, null);
            if (property == null || property.GetGetMethod(true) == null)
                throw new MissingMemberException(clock.FullName, name);
            return (Func<long>)Delegate.CreateDelegate(typeof(Func<long>), property.GetGetMethod(true));
        }
    }

    internal sealed class SavedProfileWorkload
    {
        private static SavedProfileWorkload installed;
        private readonly Assembly gameplay;
        private readonly object savedHousehold;
        private readonly Func<bool> sceneReady;
        private readonly Action startSpeed;
        private readonly Action advanceFrame;
        private Action<int> changeSpeed;
        private Func<long> readSelection;
        private Func<long> readSpeed;
        private SavedProfileClock window;
        private SavedProfileFrameDriver frameDriver;
        private LiveWeather weather;
        private LiveDeath death;
        private LiveSave save;
        private LiveEvents events;
        private LiveSims sims;
        private LiveCamera camera;
        private long nextProgress;
        private LiveState state;
        private bool ended;

        private SavedProfileWorkload(Assembly gameplay, object savedHousehold, Func<bool> sceneReady,
            Action startSpeed, Action advanceFrame)
        {
            this.gameplay = gameplay;
            this.savedHousehold = savedHousehold;
            this.sceneReady = sceneReady;
            this.startSpeed = startSpeed;
            this.advanceFrame = advanceFrame;
        }

        // Called on the Mono host thread by the normal saved-world lifecycle.
        // The advance callback must drive a complete frame using the active game's clock.
        internal static void Register(Assembly gameplay, object savedHousehold, Func<bool> sceneReady,
            Action startSpeed, Action advanceFrame)
        {
            if (installed != null)
                throw new InvalidOperationException("A saved simulation driver is already registered.");
            if (sceneReady == null || startSpeed == null || advanceFrame == null)
                throw new ArgumentException("A saved simulation driver requires readiness, speed and frame callbacks.");
            installed = new SavedProfileWorkload(gameplay, savedHousehold, sceneReady, startSpeed, advanceFrame);
        }

        internal static SavedProfileFrameDriver RegisterLive(Assembly gameplay, Assembly simInterface, object savedHousehold,
            ulong lotId, Func<bool> sceneReady, Action checkFrame, bool profile)
        {
            bool newGame = savedHousehold == null;
            if (profile && newGame)
                throw new ArgumentNullException("savedHousehold");
            // A measurement accepts live mode only.
            var inState = profile ? SavedProfileFrameDriver.BindLiveState(gameplay)
                : LiveState.BindFollowed(gameplay, newGame);
            Func<bool> ready = () => sceneReady() && inState();
            var driver = new SavedProfileFrameDriver(lotId, ready);
            var controls = profile ? null : SavedProfileSpeed.BindSpeed(gameplay, simInterface, "User");
            var isLive = SavedProfileFrameDriver.BindLiveState(gameplay);
            // The choice of a household and the town editor pause the game themselves.
            Action start = profile ? SavedProfileSpeed.Bind(gameplay, simInterface) : new Action(() =>
            {
                LiveSave.NameOpenedSlot(gameplay, simInterface);
                if (isLive())
                    controls(1);
            });
            Register(gameplay, savedHousehold, ready, start, () =>
            {
                driver.AdvanceFrame();
                checkFrame();
            });
            installed.changeSpeed = controls;
            installed.readSpeed = SavedProfileSpeed.BindCurrent(gameplay, simInterface);
            installed.frameDriver = driver;
            installed.WatchState(BootTrace.Stage);
            var state = installed.state;
            driver.Describe = installed.DescribeState;
            if (!profile)
                driver.HasLeft = () => !state.IsFollowed;
            return driver;
        }

        private void WatchState(Action<string> log)
        {
            state = new LiveState(gameplay, savedHousehold, readSpeed, log);
        }

        private string DescribeState()
        {
            return state.Describe(window == null ? 0 : window.LastElapsedTicks);
        }

        // Whether the game has left the live scene of an interactive session.
        internal static bool Ended
        {
            get { return installed != null && installed.ended; }
        }

        // Whether that game goes to its main menu.
        internal static bool LeavesForMenu
        {
            get { return Ended && installed.state.LeavesForMenu; }
        }

        internal static long Prepare()
        {
            var workload = installed;
            if (workload == null || BootTrace.HasPreparedSave())
                throw new InvalidOperationException("No active saved-world simulation driver is ready to profile.");
            if (workload.window != null)
                throw new InvalidOperationException("The saved profiling window is already prepared.");
            var window = SavedProfileClock.Begin(workload.gameplay, workload.savedHousehold,
                workload.sceneReady);
            window.Follow(workload.changeSpeed != null,
                workload.state == null ? (Func<string>)null : workload.DescribeState);
            workload.startSpeed();
            workload.window = window;
            workload.sims = LiveSims.Create(workload.gameplay, Math.Max(1, window.TargetTicks / 50), BootTrace.Stage);
            // A measured run keeps its own log.
            if (workload.changeSpeed != null)
                workload.camera = new LiveCamera(workload.gameplay, window.TargetTicks / 50, BootTrace.Stage);
            ManagedTaskBridge.KeepPlaying(true);
            if (workload.state != null)
                workload.state.Observe(0);
            return window.TargetTicks;
        }

        // The interactive host reads the selection on the Mono driver thread.
        // Cache only metadata, never the Sim or its ID across frames.
        internal static long SelectedActorGuid()
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Actor focus requires a live interactive window.");
            if (workload.readSelection == null)
                workload.readSelection = BindSelection(workload.gameplay);
            return workload.readSelection();
        }

        // The game can refuse a speed command or change the speed itself, so
        // the window compares its request with this value after each step.
        internal static long CurrentGameSpeed()
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Reading the speed requires a live interactive window.");
            return workload.readSpeed();
        }

        internal static void RequestWeather(Assembly simInterface, int season, int weather, Action<string> log)
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Requesting weather requires a live interactive window.");
            if (workload.weather != null)
                throw new InvalidOperationException("Weather is already requested.");
            workload.weather = new LiveWeather(workload.gameplay, simInterface, season, weather,
                workload.window.TargetTicks / 50, log);
        }

        // Minutes count from the start of the prepared window.
        internal static void RequestDeath(Assembly simInterface, Assembly scriptCore, int minutes, bool direct,
            Action<string> log)
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Requesting a death requires a live interactive window.");
            if (workload.death != null)
                throw new InvalidOperationException("A death is already requested.");
            workload.death = new LiveDeath(workload.gameplay, simInterface, scriptCore, workload.savedHousehold,
                minutes, direct, workload.window.TargetTicks / 3000, log);
        }

        // Minutes count from the start of the prepared window.
        internal static void RequestSave(Assembly simInterface, int minutes, Action<string> log)
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Requesting a save requires a live interactive window.");
            if (workload.save != null)
                throw new InvalidOperationException("A save is already requested.");
            workload.save = new LiveSave(workload.gameplay, simInterface, minutes,
                workload.window.TargetTicks / 3000, log);
        }

        // Minutes count from the start of the prepared window.
        internal static void RequestEvents(string requests, Action<string> log)
        {
            var workload = installed;
            if (workload == null || workload.window == null || workload.changeSpeed == null)
                throw new InvalidOperationException("Requesting events requires a live interactive window.");
            workload.events = LiveEvents.Create(workload.gameplay, workload.savedHousehold, requests,
                workload.window.TargetTicks / 3000, log);
        }

        internal static void RequestFollow(Assembly simInterface, ulong id, string name)
        {
            var workload = installed;
            if (workload == null || workload.camera == null)
                throw new InvalidOperationException("Following a Sim requires a live interactive window.");
            if ("event".Equals(name, StringComparison.OrdinalIgnoreCase))
                workload.camera.FollowEvents(simInterface,
                    () => workload.events == null ? 0 : workload.events.Focus);
            else
                workload.camera.Follow(simInterface, id, name);
        }

        private static Func<long> BindSelection(Assembly gameplay)
        {
            var marker = gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true);
            var selected = marker.GetProperty("SelectedActor", BindingFlags.Public | BindingFlags.Static);
            if (selected == null || selected.GetGetMethod() == null)
                throw new MissingMemberException(marker.FullName, "SelectedActor");
            var id = selected.PropertyType.GetProperty("ObjectId", BindingFlags.Public | BindingFlags.Instance);
            if (id == null || id.GetGetMethod() == null || id.PropertyType.FullName != "Sims3.SimIFace.ObjectGuid")
                throw new MissingMemberException(selected.PropertyType.FullName, "ObjectId");
            var value = id.PropertyType.GetField("mValue", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
            if (value == null || value.FieldType != typeof(ulong))
                throw new MissingFieldException(id.PropertyType.FullName, "mValue");
            return () =>
            {
                object actor = selected.GetValue(null, null);
                // The host's signed 64-bit transport preserves every GUID bit.
                return actor == null ? 0L : unchecked((long)(ulong)value.GetValue(id.GetValue(actor, null)));
            };
        }

        internal static long Advance(int speed)
        {
            var workload = installed;
            if (workload == null || workload.window == null)
                throw new InvalidOperationException("The saved profiling window has not been prepared.");
            if (workload.ended)
                return workload.window.LastElapsedTicks;
            if (speed != -1)
            {
                if (workload.changeSpeed == null)
                    throw new InvalidOperationException("Cannot change speed during the saved profile.");
                workload.changeSpeed(speed);
            }
            try
            {
                workload.advanceFrame();
            }
            finally
            {
                // Before the checks: a refused call may follow from a new state.
                if (workload.state != null)
                    workload.state.Observe(workload.window.LastElapsedTicks);
            }
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            if (workload.changeSpeed != null && workload.state != null && !workload.state.IsFollowed)
            {
                // The next state may already have reset the calendar.
                workload.ended = true;
                BootTrace.Stage("LIVE_SESSION_END the game left for a state that this session cannot follow; "
                    + workload.DescribeState());
                return workload.window.LastElapsedTicks;
            }
            long elapsed = workload.window.ObserveElapsedTicks();
            if (workload.weather != null)
                workload.weather.Observe(elapsed);
            if (workload.death != null)
                workload.death.Observe(elapsed);
            if (workload.save != null)
                workload.save.Observe(elapsed);
            if (workload.events != null)
                workload.events.Observe(elapsed);
            if (workload.sims != null)
                workload.sims.Observe(elapsed, workload.window.CurrentTicks);
            if (workload.camera != null)
                workload.camera.Observe(elapsed);
            var driver = workload.frameDriver;
            if (driver != null && elapsed >= workload.nextProgress)
            {
                int failures = WorldEventBridge.ObjectEventFailures;
                BootTrace.Stage("Live simulation " + elapsed + " ticks, " + driver.Frames
                    + " frames, " + driver.Dispatches + " managed dispatches"
                    + (failures == 0 ? "" : ", " + failures + " object event failures"));
                ReportScripts();
                // Report the first frame, the first clock advance and each game hour.
                long hour = Math.Max(1, workload.window.TargetTicks / 50);
                workload.nextProgress = elapsed == 0 ? 1 : checked((elapsed / hour + 1) * hour);
            }
            return elapsed;
        }

        internal static long Run()
        {
            var workload = installed;
            if (workload == null || workload.window == null)
                throw new InvalidOperationException("The saved profiling window has not been prepared.");
            try
            {
                long elapsed = workload.window.ObserveElapsedTicks();
                while (elapsed < workload.window.TargetTicks)
                    elapsed = Advance(-1);
                return elapsed;
            }
            finally
            {
                Finish();
            }
        }

        private static void ReportScripts()
        {
            foreach (string line in new[] { ScriptFailures.TakeSummary(), ScriptFailures.TakeYields(),
                ScriptFailures.TakeResetYields(), ScriptResets.TakeSummary(), ScriptRestarts.TakeSummary(), ScriptRestarts.TakePolls() })
                if (line != null)
                    BootTrace.Stage(line);
        }

        internal static void Finish()
        {
            var workload = installed;
            installed = null;
            if (workload != null && workload.death != null)
                workload.death.Stop();
            if (workload != null && workload.save != null)
                workload.save.Stop();
            if (workload != null && workload.events != null)
                workload.events.Stop();
            if (workload != null && workload.camera != null)
                workload.camera.Stop();
            ManagedTaskBridge.KeepPlaying(false);
            ReportScripts();
            if (workload != null && workload.frameDriver != null)
                workload.frameDriver.Dispose();
        }
    }
}
