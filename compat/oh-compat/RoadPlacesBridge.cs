using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Answers the managed road place search from an engine buffer.</summary>
    public static class RoadPlacesBridge
    {
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_find_places_on_road", ExactSpelling = true)]
        private static extern IntPtr Find(ulong objectId, float x, float y, float z, uint kind, uint count,
            float spacing);

        /// <summary>Same contract as the original import, with the script's Vector3 as
        /// <typeparamref name="T"/>: true with x, y, z positions and x, y, z, w rotations when
        /// enough places were found; otherwise false and null arrays.</summary>
        public static bool FindPlacesOnRoad<T>(ulong objectId, ulong[] ignore, ref T position, uint kind,
            uint count, float spacing, out float[] positions, out float[] rotations) where T : struct
        {
            positions = null;
            rotations = null;
            float[] point = Floats(position);
            if (point == null)
                return false;
            return Take(Find(objectId, point[0], point[1], point[2], kind, count, spacing),
                out positions, out rotations);
        }

        /// <summary>The three floats of a Vector3, or null for another layout.</summary>
        private static float[] Floats<T>(T value) where T : struct
        {
            if (Marshal.SizeOf(typeof(T)) != 3 * sizeof(float))
                return null;
            IntPtr buffer = Marshal.AllocHGlobal(3 * sizeof(float));
            try
            {
                Marshal.StructureToPtr(value, buffer, false);
                var values = new float[3];
                Marshal.Copy(buffer, values, 0, 3);
                return values;
            }
            finally
            {
                Marshal.FreeHGlobal(buffer);
            }
        }

        /// <summary>Reads and frees the engine buffer: the answer, the place count, then the
        /// positions and the rotations.</summary>
        public static bool Take(IntPtr buffer, out float[] positions, out float[] rotations)
        {
            positions = null;
            rotations = null;
            if (buffer == IntPtr.Zero)
                return false;
            try
            {
                int words = Marshal.ReadInt32(buffer);
                if (words < 2)
                    return false;
                int found = Marshal.ReadInt32(buffer, 2 * sizeof(int));
                if (found < 0 || found > (int.MaxValue / sizeof(float) - 2) / 7 || words != 2 + 7 * found)
                    return false;
                if (Marshal.ReadInt32(buffer, sizeof(int)) == 0)
                    return false;
                var values = new float[7 * found];
                if (values.Length != 0)
                    Marshal.Copy(IntPtr.Add(buffer, 3 * sizeof(int)), values, 0, values.Length);
                positions = new float[3 * found];
                rotations = new float[4 * found];
                Array.Copy(values, 0, positions, 0, positions.Length);
                Array.Copy(values, positions.Length, rotations, 0, rotations.Length);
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
            var import = world.Methods.SingleOrDefault(method => method.Name == "World_FindPlacesOnRoad"
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Boolean"
                && method.Parameters.Count == 8
                && method.Parameters[0].ParameterType.FullName == "System.UInt64"
                && method.Parameters[1].ParameterType.FullName == "System.UInt64[]"
                && method.Parameters[2].ParameterType.IsByReference
                && method.Parameters[3].ParameterType.FullName == "System.UInt32"
                && method.Parameters[4].ParameterType.FullName == "System.UInt32"
                && method.Parameters[5].ParameterType.FullName == "System.Single"
                && method.Parameters[6].ParameterType.FullName == "System.Single[]&"
                && method.Parameters[7].ParameterType.FullName == "System.Single[]&");
            if (import == null)
                return false;
            var vector = ((ByReferenceType)import.Parameters[2].ParameterType).ElementType;
            var bridge = new GenericInstanceMethod(
                module.ImportReference(typeof(RoadPlacesBridge).GetMethod("FindPlacesOnRoad")));
            bridge.GenericArguments.Add(vector);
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
