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
            const BindingFlags publicStatic = BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly;
            var gameflow = gameplay.GetType("Sims3.Gameplay.Gameflow", true);
            var speed = simInterface.GetType("Sims3.SimIFace.Gameflow+GameSpeed", true);
            var context = gameflow.GetNestedType("SetGameSpeedContext", BindingFlags.Public);
            if (context == null)
                throw new MissingMemberException(gameflow.FullName, "SetGameSpeedContext");

            var set = gameflow.GetMethod("SetGameSpeed", publicStatic, null, new[] { speed, context }, null);
            if (set == null || set.ReturnType != typeof(void))
                throw new MissingMethodException(gameflow.FullName, "SetGameSpeed(GameSpeed, SetGameSpeedContext)");
            var current = gameflow.GetProperty("CurrentGameSpeed", publicStatic, null, speed, Type.EmptyTypes, null);
            if (current == null || current.GetGetMethod() == null)
                throw new MissingMemberException(gameflow.FullName, "CurrentGameSpeed");

            object triple = Enum.Parse(speed, "Triple");
            var arguments = new[] { triple, Enum.Parse(context, "Automation") };
            return () =>
            {
                set.Invoke(null, arguments);
                if (!Equals(current.GetValue(null, null), triple))
                    throw new InvalidOperationException("The original Gameflow did not enter Triple speed.");
            };
        }
    }
}
