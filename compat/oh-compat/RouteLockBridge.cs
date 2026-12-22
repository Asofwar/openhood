using System;
using System.Linq;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Marshals counted lock keys and dispatches routing and portal events.</summary>
    public static class RouteLockBridge
    {
        private delegate uint PortalListener(ulong lot, ulong router, ulong owner, short from, short to, bool locked);
        private delegate bool RouteListener(ulong router, ulong source, uint kind,
            float x, float y, float z, float sx, float sy, float sz, float dx, float dy, float dz,
            float travelled, float remaining, uint data, uint data2);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int RouteDispatch(ulong router, ulong source, uint kind,
            float x, float y, float z, float sx, float sy, float sz, float dx, float dy, float dz,
            float travelled, float remaining, uint data, uint data2);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int PortalQuery(ulong lot, ulong router, ulong owner, ushort from, ushort to,
            byte locked, out uint result);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int StairDispatch(ulong stairs, ulong actor, byte success);
        private static readonly StairDispatch stairDispatch = FinishStairs;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_stair_callback_v1", ExactSpelling = true)]
        private static extern int EnableStairs(IntPtr callback);

        private static int FinishStairs(ulong stairs, ulong actor, byte success)
        {
            try
            {
                var type = Type.GetType("Sims3.Gameplay.Core.Stairs, Sims3GameplaySystems", true);
                var method = type.GetMethod("OnStairsCompleted",
                    System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic |
                    System.Reflection.BindingFlags.Public, null,
                    new[] { typeof(ulong), typeof(ulong), typeof(bool) }, null);
                if (method == null)
                    throw new MissingMethodException(type.FullName, "OnStairsCompleted");
                method.Invoke(null, new object[] { stairs, actor, success != 0 });
                return 1;
            }
            catch (Exception error)
            {
                return ManagedTaskBridge.CallbackStatus("stairs", actor, error, 0);
            }
        }

        private static readonly PortalQuery portalQuery = QueryPortalLocked;
        private static volatile PortalListener portalListener;
        private static readonly RouteDispatch routeDispatch = DispatchRouteEvent;
        private static volatile RouteListener routeListener;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_portal_locked", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_route_event", ExactSpelling = true)]
        private static extern int EnableRouteEvent(IntPtr callback);

        internal static void EnableCallbacks()
        {
            if (EnableStairs(Marshal.GetFunctionPointerForDelegate(stairDispatch)) != 1)
                throw new InvalidOperationException("Unable to initialize the stair callback.");
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(portalQuery)) != 1)
                throw new InvalidOperationException("Unable to initialize the portal lock callback.");
            if (EnableRouteEvent(Marshal.GetFunctionPointerForDelegate(routeDispatch)) != 1)
                throw new InvalidOperationException("Unable to initialize the routing callback.");
            RouteQueryBridge.Enable();
        }

        internal static Delegate BindRouteMethod(uint id, System.Reflection.MethodInfo method)
        {
            return method == null ? null : Delegate.CreateDelegate(
                id == 57 ? typeof(RouteListener) : typeof(PortalListener), method);
        }

        /// <summary>Accepts the current invocation list for OnRoutingEvent and OnPortalLocked.</summary>
        public static bool TryRegisterRouteCallback(uint eventId, Delegate handler)
        {
            // Bind Invoke on the combined delegate so all listeners run, including instance methods.
            if (eventId == 57)
                routeListener = handler == null ? null : (RouteListener)Delegate.CreateDelegate(
                    typeof(RouteListener), handler, handler.GetType().GetMethod("Invoke"));
            else if (eventId == 59)
                portalListener = handler == null ? null : (PortalListener)Delegate.CreateDelegate(
                    typeof(PortalListener), handler, handler.GetType().GetMethod("Invoke"));
            else
                return false;
            return true;
        }

        private static int DispatchRouteEvent(ulong router, ulong source, uint kind,
            float x, float y, float z, float sx, float sy, float sz, float dx, float dy, float dz,
            float travelled, float remaining, uint data, uint data2)
        {
            var listener = routeListener;
            if (listener == null)
                return -1;
            try
            {
                return listener(router, source, kind, x, y, z, sx, sy, sz, dx, dy, dz,
                    travelled, remaining, data, data2) ? 1 : 0;
            }
            catch (Exception error)
            {
                // Only the script runs above. The event itself was sent.
                ManagedTaskBridge.CallbackFailed("route event " + kind, router, error);
                return 0;
            }
        }

        private const uint PortalIsLocked = 1;
        private static readonly bool traceLocks =
            Environment.GetEnvironmentVariable("OPENHOOD_ROUTE_TRACE") == "1";
        private static readonly System.Collections.Generic.HashSet<string> tracedLocks =
            new System.Collections.Generic.HashSet<string>();

        // The script answers only "locked". These are the values its common
        // door rules compare; privacy, animals, owner lists, resort rooms and
        // the rules of other portals are not among them.
        private static void TraceLock(ulong lot, ulong router, ulong owner, short from, short to, bool initial)
        {
            string pass = " router=" + router.ToString("X16") + " owner=" + owner.ToString("X16")
                + " from=" + from + " to=" + to;
            string values;
            try
            {
                values = LockValues(ScriptObject(router), ScriptObject(owner), from, to);
            }
            catch (Exception error)
            {
                values = " unread=" + error.GetBaseException().GetType().Name;
            }
            WriteLock("ROUTE_LOCK lot=" + lot.ToString("X16") + pass
                + " initial=" + (initial ? 1 : 0) + values);
        }

        // Once for each cause: a door may be locked again for another one. A
        // trace that cannot be written must not become an answer to the plan.
        internal static void WriteLock(string line)
        {
            lock (tracedLocks)
                if (!tracedLocks.Add(line))
                    return;
            try
            {
                Console.Error.WriteLine(line);
            }
            catch (System.IO.IOException)
            {
            }
        }

        // The lookup the script's own handler has just made for both objects.
        private static object ScriptObject(ulong guid)
        {
            Type simulator = Type.GetType("Sims3.SimIFace.Simulator, SimIFace", true);
            Type id = simulator.Assembly.GetType("Sims3.SimIFace.ObjectGuid", true);
            object proxy = simulator.GetMethod("GetProxy", new[] { id })
                .Invoke(null, new[] { Activator.CreateInstance(id, guid) });
            return proxy == null ? null
                : simulator.Assembly.GetType("Sims3.SimIFace.IScriptProxy", true).GetProperty("Target").GetValue(proxy, null);
        }

        // Reads fields only. A value the object does not have is left out.
        internal static string LockValues(object sim, object portal, int from, int to)
        {
            var line = new System.Text.StringBuilder(" type=")
                .Append(portal == null ? "none" : portal.GetType().FullName.Replace("Sims3.Gameplay.", ""));
            object value;
            if (Read(portal, "mLockType", out value))
                line.Append(" lock=").Append(value);
            if (Read(portal, "mLockOwner", out value))
                line.Append(" lockowner=").Append(Identity(value));
            if (Read(portal, "mOneWayDestinationRoomId", out value))
                line.Append(" oneway=").Append(Convert.ToInt32(value) == NoRoom ? "none" : value.ToString());
            object rooms;
            if (Read(portal, "mLotCurrent", out value) && Read(value, "mSavedData", out value)
                && Read(value, "mHiddenRooms", out rooms) && rooms is System.Collections.IList)
            {
                var hidden = (System.Collections.IList)rooms;
                line.Append(" hidden=").Append(hidden.Contains(from) ? 1 : 0).Append(hidden.Contains(to) ? 1 : 0);
            }
            object gender, about, flags;
            Read(sim, "mSimDescription", out about);
            if (Read(portal, "mGender", out gender))
                line.Append(" gender=").Append(gender);
            if (Read(about, "mSimFlags", out flags) && flags is Enum)
                line.Append(" simgender=").Append(Enum.ToObject(flags.GetType(),
                    Convert.ToUInt32(flags) & Convert.ToUInt32(Enum.Parse(flags.GetType(), "GenderMask"))));
            return line.Append(" sim=").Append(Identity(about)).ToString();
        }

        // The game's mark for a door that is open both ways.
        private const int NoRoom = 0x8FFF;

        private static string Identity(object about)
        {
            object id;
            return Read(about, "mSimDescriptionId", out id) ? ((ulong)id).ToString("X16") : "none";
        }

        private static bool Read(object from, string name, out object value)
        {
            value = null;
            for (Type at = from == null ? null : from.GetType(); at != null; at = at.BaseType)
            {
                var field = at.GetField(name, System.Reflection.BindingFlags.Instance
                    | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
                    | System.Reflection.BindingFlags.DeclaredOnly);
                if (field == null)
                    continue;
                value = field.GetValue(from);
                return true;
            }
            return false;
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
                if (result == PortalIsLocked && traceLocks)
                    TraceLock(lot, router, owner, unchecked((short)from), unchecked((short)to), locked != 0);
                return 1;
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("portal lock", owner, error);
                return 2;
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
            bool callbacks = RedirectRouteRegistration(module);
            return route || footprint || callbacks;
        }

        private static bool RedirectRouteRegistration(ModuleDefinition module)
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

            var bridge = module.ImportReference(typeof(RouteLockBridge).GetMethod("TryRegisterRouteCallback"));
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
