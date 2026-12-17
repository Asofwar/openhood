using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>
    /// Passes the scripts' sound array calls to the native mixer with the object IDs as a plain
    /// array. The original imports marshal the IDs as a COM safe array, which the host does not
    /// provide; their calls are redirected here.
    /// </summary>
    public static class SoundArrayBridge
    {
        private const string StartImport = "Audio_StartSoundArrayImpl";
        private const string UpdateImport = "Audio_UpdateSoundArrayImpl";

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_audio_start_sound_array", ExactSpelling = true)]
        private static extern uint StartNative([MarshalAs(UnmanagedType.LPWStr)] string label,
            [MarshalAs(UnmanagedType.LPWStr)] string soundNames, ulong[] objectIds, int count);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_audio_update_sound_array", ExactSpelling = true)]
        private static extern int UpdateNative(uint id, [MarshalAs(UnmanagedType.LPWStr)] string soundNames,
            ulong[] objectIds, int count);

        /// <summary>Same effect as the original start import.</summary>
        public static uint Start(string label, string soundNames, ulong[] objectIds)
        {
            return StartNative(label ?? string.Empty, soundNames ?? string.Empty, objectIds,
                objectIds == null ? 0 : objectIds.Length);
        }

        /// <summary>Same effect as the original update import.</summary>
        public static bool Update(uint id, string soundNames, ulong[] objectIds)
        {
            return UpdateNative(id, soundNames ?? string.Empty, objectIds,
                objectIds == null ? 0 : objectIds.Length) != 0;
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var type = module.GetType("ScriptCore.Audio");
            if (type == null)
                return false;
            var start = Import(type, StartImport, "System.UInt32", "System.String", "System.String");
            var update = Import(type, UpdateImport, "System.Boolean", "System.UInt32", "System.String");
            bool redirected = false;
            if (start != null)
                redirected |= Retarget(module, type, start, "Start");
            if (update != null)
                redirected |= Retarget(module, type, update, "Update");
            return redirected;
        }

        private static MethodDefinition Import(TypeDefinition type, string name, string result, string first,
            string second)
        {
            return type.Methods.SingleOrDefault(method => method.Name == name
                && method.PInvokeInfo != null && method.PInvokeInfo.EntryPoint == name
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == result
                && method.Parameters.Count == 3
                && method.Parameters[0].ParameterType.FullName == first
                && method.Parameters[1].ParameterType.FullName == second
                && method.Parameters[2].ParameterType.FullName == "System.UInt64[]");
        }

        private static bool Retarget(ModuleDefinition module, TypeDefinition type, MethodDefinition import,
            string replacement)
        {
            var calls = type.Methods.Where(method => method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call
                    && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (calls.Length == 0)
                return false;
            var bridge = module.ImportReference(typeof(SoundArrayBridge).GetMethod(replacement));
            foreach (var call in calls)
                call.Operand = bridge;
            return true;
        }
    }
}
