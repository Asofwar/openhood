using System;
using System.Reflection;

namespace OpenHood.Compat
{
    /// <summary>Starts the installed finalizer task through the game's managed simulator.</summary>
    public static class TaskProbe
    {
        public static bool StartInstalled()
        {
            ManagedTaskBridge.EnableLegacyRegistration();
            Assembly scriptCore = Assembly.Load("ScriptCore");
            Activator.CreateInstance(scriptCore.GetType("ScriptCore.Simulator", true));

            Assembly simInterface = Assembly.Load("SimIFace");
            Type finalizer = simInterface.GetType("Sims3.SimIFace.FinalizerTask", true);
            MethodInfo initialize = finalizer.GetMethod(
                "StaticInitialize", BindingFlags.Public | BindingFlags.Static);
            if (initialize == null)
                throw new InvalidOperationException("Installed finalizer initializer was not found.");
            initialize.Invoke(null, null);
            ManagedTaskBridge.CheckFailures();

            FieldInfo instance = finalizer.GetField(
                "sInstance", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
            Type contract = simInterface.GetType("Sims3.SimIFace.ITask", true);
            PropertyInfo objectId = contract.GetProperty("ObjectId");
            if (instance == null || objectId == null)
                throw new InvalidOperationException("Installed finalizer identity was not found.");

            object task = instance.GetValue(null);
            if (task == null)
                throw new InvalidOperationException("Installed finalizer was not initialized.");
            object assignedId = objectId.GetValue(task, null);
            object emptyId = Activator.CreateInstance(objectId.PropertyType, new object[] { 0UL });
            return !Equals(assignedId, emptyId);
        }
    }
}
