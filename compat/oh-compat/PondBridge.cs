using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Fills the array arguments of the managed pond queries from engine buffers.</summary>
    public static class PondBridge
    {
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_pond_ids", ExactSpelling = true)]
        private static extern IntPtr PondIds(ulong lotId);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_pond_positions", ExactSpelling = true)]
        private static extern IntPtr PondPositions(ulong lotId);

        /// <summary>Same contract as the original import: true with every pond id of the lot,
        /// possibly none; false for an unknown lot, leaving the array as it was.</summary>
        public static bool GetAllPondIds(ulong lotId, ref uint[] ids)
        {
            return TakeIds(PondIds(lotId), ref ids);
        }

        /// <summary>Same contract as the original import: true with x, y, z per lot pond;
        /// false for the world, an unknown lot or a lot without ponds.</summary>
        public static bool FindPondRepresentativePositions(ulong lotId, ref float[] positions)
        {
            return PuddleBridge.Take(PondPositions(lotId), ref positions);
        }

        /// <summary>Copies and frees a buffer of words: their number, the id count, the ids.</summary>
        public static bool TakeIds(IntPtr buffer, ref uint[] ids)
        {
            if (buffer == IntPtr.Zero)
                return false;
            try
            {
                int words = Marshal.ReadInt32(buffer);
                int count = Marshal.ReadInt32(buffer, sizeof(int));
                if (words < 1 || count < 0 || count != words - 1)
                    return false;
                var values = new int[count];
                Marshal.Copy(IntPtr.Add(buffer, 2 * sizeof(int)), values, 0, count);
                ids = values.Select(value => unchecked((uint)value)).ToArray();
                return true;
            }
            finally
            {
                Marshal.FreeCoTaskMem(buffer);
            }
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var world = module.GetType("ScriptCore.World");
            if (world == null)
                return false;
            bool ids = RedirectImport(module, world, "World_GetAllPondIds", "System.UInt32[]&", "GetAllPondIds");
            bool positions = RedirectImport(module, world, "World_FindPondRepresentativePositions",
                "System.Single[]&", "FindPondRepresentativePositions");
            return ids || positions;
        }

        private static bool RedirectImport(ModuleDefinition module, TypeDefinition world, string name,
            string arrayType, string bridgeName)
        {
            var import = world.Methods.SingleOrDefault(method => method.Name == name
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Boolean"
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "System.UInt64"
                && method.Parameters[1].ParameterType.FullName == arrayType);
            if (import == null)
                return false;
            var bridge = module.ImportReference(typeof(PondBridge).GetMethod(bridgeName));
            bool redirected = false;
            foreach (var type in module.GetTypes())
            {
                foreach (var method in type.Methods.Where(method => method.HasBody))
                {
                    foreach (var instruction in method.Body.Instructions)
                    {
                        if (instruction.OpCode == OpCodes.Call && ReferenceEquals(instruction.Operand, import))
                        {
                            instruction.Operand = bridge;
                            redirected = true;
                        }
                    }
                }
            }
            return redirected;
        }
    }
}
