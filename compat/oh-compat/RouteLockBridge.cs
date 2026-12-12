using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Passes the managed key count before Mono marshals either route lock array.</summary>
    public static class RouteLockBridge
    {
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_route_set_lock_keys", ExactSpelling = true)]
        private static extern void SetRoute(uint handle,
            [In, MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.U8, SizeParamIndex = 2)] ulong[] keys,
            int count);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_footprint_set_lock_keys", ExactSpelling = true)]
        private static extern void SetFootprint(ulong owner, uint selector,
            [In, MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.U8, SizeParamIndex = 3)] ulong[] keys,
            int count);

        /// <summary>Forwards a route's replacement keys. Null and empty clear the set.</summary>
        public static void SetRouteLockKeys(uint handle, ulong[] keys)
        {
            SetRoute(handle, keys, keys == null ? 0 : keys.Length);
        }

        /// <summary>Forwards replacement keys for the owner's selected footprint lock.</summary>
        public static void SetFootprintLockKeys(ulong owner, uint selector, ulong[] keys)
        {
            SetFootprint(owner, selector, keys, keys == null ? 0 : keys.Length);
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            bool route = Redirect(module, "ScriptCore.Route", "SetLockKeys",
                "Route_SetLockKeys", "SetRouteLockKeys");
            bool footprint = Redirect(module, "ScriptCore.RouteManager", "FootprintSetLockKeys",
                "RouteManager_FootprintSetLockKeys", "SetFootprintLockKeys");
            return route || footprint;
        }

        private static bool Redirect(ModuleDefinition module, string typeName, string wrapperName,
            string entryPoint, string bridgeName)
        {
            var type = module.GetType(typeName);
            if (type == null)
                return false;
            var bridge = typeof(RouteLockBridge).GetMethod(bridgeName);
            var parameters = bridge.GetParameters().Select(parameter => parameter.ParameterType.FullName);
            var import = type.Methods.SingleOrDefault(method => method.Name == entryPoint
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Void"
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(parameters));
            if (import == null)
                return false;
            var array = import.Parameters.Last().MarshalInfo as SafeArrayMarshalInfo;
            if (array == null || array.ElementType != VariantType.UI8)
                return false;
            var calls = type.Methods.Where(method => method.Name == wrapperName && method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call
                    && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (calls.Length != 1)
                return false;
            calls[0].Operand = module.ImportReference(bridge);
            return true;
        }
    }
}
