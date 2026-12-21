using System;
using System.Reflection;

namespace OpenHood.Compat
{
    internal static class SavedProfileSpeed
    {
        // Binding does not touch the live game. SavedProfileWorkload invokes the
        // callback after verifying scene readiness and the selected household.
        internal static Action Bind(Assembly gameplay, Assembly simInterface)
        {
            var request = BindSpeed(gameplay, simInterface, "Automation");
            return () => request(3);
        }

        internal static Action<int> BindSpeed(Assembly gameplay, Assembly simInterface, string requestContext)
        {
            const BindingFlags publicStatic = BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly;
            var gameflow = gameplay.GetType("Sims3.Gameplay.Gameflow", true);
            var speed = simInterface.GetType("Sims3.SimIFace.Gameflow+GameSpeed", true);
            var context = gameflow.GetNestedType("SetGameSpeedContext", BindingFlags.Public);
            if (context == null)
                throw new MissingMemberException(gameflow.FullName, "SetGameSpeedContext");

            var set = gameflow.GetMethod("SetGameSpeed", publicStatic, null, new[] { speed, context }, null);
            if (set == null || set.ReturnType != typeof(void))
                throw new MissingMethodException(gameflow.FullName, "SetGameSpeed(GameSpeed, SetGameSpeedContext)");
            var current = CurrentSpeed(gameflow, speed);

            var source = Enum.Parse(context, requestContext);
            var speeds = new[]
            {
                Enum.Parse(speed, "Pause"), Enum.Parse(speed, "Normal"),
                Enum.Parse(speed, "Double"), Enum.Parse(speed, "Triple")
            };
            return level =>
            {
                if (level < 0 || level >= speeds.Length)
                    throw new ArgumentOutOfRangeException("level");
                object requested = speeds[level];
                set.Invoke(null, new[] { requested, source });
                // User input is a command. Gameflow can toggle Pause back to
                // its saved speed or ignore a request while controls are locked.
                // Automation must reach the exact speed before measurement.
                if (requestContext != "User" && !Equals(current.GetValue(null, null), requested))
                    throw new InvalidOperationException("The original Gameflow did not enter " + requested + " speed.");
            };
        }

        internal static Func<long> BindCurrent(Assembly gameplay, Assembly simInterface)
        {
            var current = CurrentSpeed(gameplay.GetType("Sims3.Gameplay.Gameflow", true),
                simInterface.GetType("Sims3.SimIFace.Gameflow+GameSpeed", true));
            return () => Convert.ToInt64(current.GetValue(null, null));
        }

        private static PropertyInfo CurrentSpeed(Type gameflow, Type speed)
        {
            var current = gameflow.GetProperty("CurrentGameSpeed",
                BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly, null, speed, Type.EmptyTypes, null);
            if (current == null || current.GetGetMethod() == null)
                throw new MissingMemberException(gameflow.FullName, "CurrentGameSpeed");
            return current;
        }
    }
}
