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

        private SavedProfileClock(Assembly gameplay, object savedHousehold, Func<bool> sceneReady)
        {
            if (gameplay == null)
                throw new ArgumentNullException("gameplay");
            if (sceneReady == null)
                throw new ArgumentNullException("sceneReady");
            var householdType = gameplay.GetType("Sims3.Gameplay.CAS.Household", true);
            if (!householdType.IsInstanceOfType(savedHousehold))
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

        internal long ObserveElapsedTicks()
        {
            if (invalid)
                throw new InvalidOperationException("The saved profile window was invalidated.");

            try
            {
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
            if (!sceneReady() || !ReferenceEquals(activeHousehold.GetValue(null, null), savedHousehold))
                throw new InvalidOperationException("The selected saved household is not active in a ready scene.");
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
        private readonly Action useFastSpeed;
        private readonly Action advanceFrame;
        private SavedProfileClock window;
        private IDisposable frameDriver;

        private SavedProfileWorkload(Assembly gameplay, object savedHousehold, Func<bool> sceneReady,
            Action useFastSpeed, Action advanceFrame)
        {
            this.gameplay = gameplay;
            this.savedHousehold = savedHousehold;
            this.sceneReady = sceneReady;
            this.useFastSpeed = useFastSpeed;
            this.advanceFrame = advanceFrame;
        }

        // Called on the Mono host thread by the normal saved-world lifecycle.
        // The advance callback must drive a complete frame using the active game's clock.
        internal static void Register(Assembly gameplay, object savedHousehold, Func<bool> sceneReady,
            Action useFastSpeed, Action advanceFrame)
        {
            if (installed != null)
                throw new InvalidOperationException("A saved simulation driver is already registered.");
            if (sceneReady == null || useFastSpeed == null || advanceFrame == null)
                throw new ArgumentException("A saved simulation driver requires readiness, speed and frame callbacks.");
            installed = new SavedProfileWorkload(gameplay, savedHousehold, sceneReady, useFastSpeed, advanceFrame);
        }

        internal static void RegisterLive(Assembly gameplay, Assembly simInterface, object savedHousehold,
            ulong lotId, Func<bool> sceneReady)
        {
            var driver = new SavedProfileFrameDriver(lotId, sceneReady);
            Register(gameplay, savedHousehold, sceneReady, SavedProfileSpeed.Bind(gameplay, simInterface),
                driver.AdvanceFrame);
            installed.frameDriver = driver;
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
            workload.useFastSpeed();
            workload.window = window;
            return window.TargetTicks;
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
                {
                    workload.advanceFrame();
                    ManagedTaskBridge.CheckFailures();
                    ResourceBridge.CheckFailures();
                    elapsed = workload.window.ObserveElapsedTicks();
                }
                return elapsed;
            }
            finally
            {
                installed = null;
                if (workload.frameDriver != null)
                    workload.frameDriver.Dispose();
            }
        }
    }
}
