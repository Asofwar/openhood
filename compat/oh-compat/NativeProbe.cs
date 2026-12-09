using System;
using System.Reflection;

namespace OpenHood.Compat
{
    /// <summary>Exercises the opaque ABI adapter against installed import declarations.</summary>
    public static class NativeProbe
    {
        public static bool ScalarDefault()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            var method = FindImport(scriptCore, "ScriptCore.World", "World_GetUpdateLightRigsImpl");
            return Equals(method.Invoke(null, null), false);
        }

        public static bool BStrDefault()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            var method = FindImport(scriptCore, "ScriptCore.StreamHost", "StreamHost_WriteStringUTF8");
            return Equals(method.Invoke(null, new object[] { 0U, "A\0\u0411" }), 0);
        }

        public static bool ReferenceDefaults()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            var count = FindImport(scriptCore, "ScriptCore.Queries", "Query_CountObjects");
            var countResult = count.Invoke(null, new object[] { typeof(object) });
            var objects = FindImport(scriptCore, "ScriptCore.Queries", "Query_GetObjects");
            var objectResult = objects.Invoke(null, new object[] { typeof(object) });
            var task = FindImport(scriptCore, "ScriptCore.UTFConnectorSimulator", "Simulator_GetTaskImpl");
            var taskResult = task.Invoke(null, new object[] { 0UL, false });
            return Equals(countResult, 0U) && objectResult == null && taskResult == null;
        }

        private static MethodInfo FindImport(Assembly assembly, string typeName, string name)
        {
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
            var method = assembly.GetType(typeName, true).GetMethod(name, flags);
            if (method == null || (method.Attributes & MethodAttributes.PinvokeImpl) == 0)
                throw new InvalidOperationException("Native probe import not found: " + name);
            return method;
        }
    }
}
