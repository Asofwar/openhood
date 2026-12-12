using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Fills the rain puddle array of the managed lot query from an engine buffer.</summary>
    public static class PuddleBridge
    {
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_rain_puddles", ExactSpelling = true)]
        private static extern IntPtr Puddles(ulong lotId);

        /// <summary>Same contract as the original import: true with x, y, z triples when the lot
        /// has puddles; otherwise false and the array is left as it was.</summary>
        public static bool GetRainPuddlesOnLot(ulong lotId, ref float[] positions)
        {
            return Take(Puddles(lotId), ref positions);
        }

        /// <summary>Copies and frees a count-prefixed buffer of x, y, z triples.</summary>
        public static bool Take(IntPtr buffer, ref float[] positions)
        {
            if (buffer == IntPtr.Zero)
                return false;
            try
            {
                int count = Marshal.ReadInt32(buffer);
                if (count <= 0 || count % 3 != 0 || count > int.MaxValue / sizeof(float) - 1)
                    return false;
                var values = new float[count];
                Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), values, 0, count);
                positions = values;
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
            var import = world.Methods.SingleOrDefault(method => method.Name == "World_GetRainPuddlesOnLotImpl"
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Boolean"
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "System.UInt64"
                && method.Parameters[1].ParameterType.FullName == "System.Single[]&");
            if (import == null)
                return false;
            var bridge = module.ImportReference(typeof(PuddleBridge).GetMethod("GetRainPuddlesOnLot"));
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
