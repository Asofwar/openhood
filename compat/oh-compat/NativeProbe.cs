using System;
using System.Linq;
using System.Reflection;

namespace OpenHood.Compat
{
    /// <summary>Exercises the opaque ABI adapter against installed import declarations.</summary>
    public static class NativeProbe
    {
        public static bool LightRigUpdatesWithoutScene()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            const string world = "ScriptCore.World";
            var read = FindImport(scriptCore, world, "World_GetUpdateLightRigsImpl");
            var write = FindImport(scriptCore, world, "World_SetUpdateLightRigsImpl");
            if (!Equals(read.Invoke(null, null), true))
                return false;
            // The update switch belongs to a scene. Before mounting one a write cannot stick.
            write.Invoke(null, new object[] { false });
            return Equals(read.Invoke(null, null), true);
        }

        public static bool BStrClosedStream()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            var method = FindImport(scriptCore, "ScriptCore.StreamHost", "StreamHost_WriteStringUTF8");
            return Equals(method.Invoke(null, new object[] { 0U, "A\0\u0411" }), -2);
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

        public static bool VideoSettings()
        {
            Assembly scriptCore = Assembly.Load("ScriptCore");
            const string recorder = "ScriptCore.VideoRecorder";
            var method = FindImport(scriptCore, recorder, "VideoRecorder_GetSettings");
            var first = method.Invoke(null, null) as int[];
            var second = method.Invoke(null, null) as int[];
            var expected = new[] { 0, 0, 0, 0, 60, 0, 0, 0 };
            if (first == null || second == null || ReferenceEquals(first, second)
                || !first.SequenceEqual(expected) || !second.SequenceEqual(expected))
                return false;

            Activator.CreateInstance(scriptCore.GetType(recorder, true));
            var facade = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.VideoRecording.VideoRecorder", true);
            const BindingFlags flags = BindingFlags.Public | BindingFlags.Static;
            var settings = facade.GetProperty("Settings", flags).GetValue(null, null);
            var status = facade.GetProperty("Status", flags).GetValue(null, null);
            return settings != null && status != null && Convert.ToUInt32(status) == 0U;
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
