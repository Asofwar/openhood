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
}
