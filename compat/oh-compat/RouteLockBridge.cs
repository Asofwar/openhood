using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Marshals counted route lock keys and dispatches portal access checks.</summary>
    public static class RouteLockBridge
    {
        private delegate uint PortalListener(ulong lot, ulong router, ulong owner, short from, short to, bool locked);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int PortalQuery(ulong lot, ulong router, ulong owner, ushort from, ushort to,
            byte locked, out uint result);

        private static readonly PortalQuery portalQuery = QueryPortalLocked;
        private static volatile PortalListener portalListener;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_portal_locked", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void EnablePortalLocked()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(portalQuery)) != 1)
                throw new InvalidOperationException("Unable to initialize the portal lock callback.");
        }

        /// <summary>Accepts the current invocation list for WorldEvent.OnPortalLocked only.</summary>
        public static bool TryRegisterPortalLocked(uint eventId, Delegate handler)
        {
            if (eventId != 59)
                return false;
            // Bind Invoke on the combined delegate so all listeners run, including instance methods.
            portalListener = handler == null ? null : (PortalListener)Delegate.CreateDelegate(
                typeof(PortalListener), handler, handler.GetType().GetMethod("Invoke"));
            return true;
        }

        private static int QueryPortalLocked(ulong lot, ulong router, ulong owner, ushort from, ushort to,
            byte locked, out uint result)
        {
            result = 0;
            var listener = portalListener;
            if (listener == null || locked > 1)
                return 0;
            try
            {
                result = listener(lot, router, owner, unchecked((short)from), unchecked((short)to), locked != 0);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Portal lock callback failed for " + owner + ": " + error);
                return 0;
            }
        }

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
            bool portal = RedirectPortalRegistration(module);
            return route || footprint || portal;
        }

        private static bool RedirectPortalRegistration(ModuleDefinition module)
        {
            const string entry = "World_RegisterCallbackDelegateImpl";
            var world = module.GetType("ScriptCore.World");
            if (world == null)
                return false;
            var wrapper = world.Methods.SingleOrDefault(method => method.Name == "RegisterCallbackDelegate"
                && !method.IsStatic && method.HasBody && method.ReturnType.FullName == "System.Void"
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "Sims3.SimIFace.WorldEvent"
                && method.Parameters[1].ParameterType.FullName == "System.Delegate");
            if (wrapper == null)
                return false;
            var body = wrapper.Body.Instructions;
            if (body.Count != 4 || body[0].OpCode != OpCodes.Ldarg_1 || body[1].OpCode != OpCodes.Ldarg_2
                || body[2].OpCode != OpCodes.Call || body[3].OpCode != OpCodes.Ret)
                return false;
            var import = body[2].Operand as MethodDefinition;
            if (import == null || import.DeclaringType != world || import.Name != entry || !import.IsStatic
                || !import.IsPInvokeImpl || import.PInvokeInfo.EntryPoint != entry
                || !string.Equals(import.PInvokeInfo.Module.Name, "Sims3Common.dll", StringComparison.OrdinalIgnoreCase)
                || import.ReturnType.FullName != "System.Void" || import.Parameters.Count != 2
                || import.Parameters[0].ParameterType.FullName != "System.UInt32"
                || import.Parameters[1].ParameterType.FullName != "System.Delegate")
                return false;

            var bridge = module.ImportReference(typeof(RouteLockBridge).GetMethod("TryRegisterPortalLocked"));
            var first = body[0];
            var il = wrapper.Body.GetILProcessor();
            il.InsertBefore(first, il.Create(OpCodes.Ldarg_1));
            il.InsertBefore(first, il.Create(OpCodes.Ldarg_2));
            il.InsertBefore(first, il.Create(OpCodes.Call, bridge));
            il.InsertBefore(first, il.Create(OpCodes.Brfalse, first));
            il.InsertBefore(first, il.Create(OpCodes.Ret));
            return true;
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
