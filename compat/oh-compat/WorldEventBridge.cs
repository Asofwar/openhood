using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    internal static class WorldEventBridge
    {
        private sealed class Binding
        {
            internal string TypeName, MethodName;
            internal Delegate Handler;
            private MethodInfo found;

            // One placement search asks a handler many hundred times, and the names
            // of all loaded assemblies cost more than the handler. The names of a
            // binding never change, and a loaded type stays; a missing one is
            // looked for again.
            internal MethodInfo Resolve()
            {
                return found ?? (found = Find());
            }

            private MethodInfo Find()
            {
                if (string.IsNullOrEmpty(TypeName) || string.IsNullOrEmpty(MethodName)) return null;
                int sep = TypeName.IndexOf(',');
                string fullName = sep < 0 ? TypeName : TypeName.Substring(0, sep).Trim();
                string owner = sep < 0 ? null : TypeName.Substring(sep + 1).Split(',')[0].Trim();
                foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies())
                {
                    if (!string.IsNullOrEmpty(owner) && assembly.GetName().Name != owner) continue;
                    Type type = assembly.GetType(fullName, false);
                    if (type != null)
                        return type.GetMethod(MethodName, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
                }
                return null;
            }
        }

        private static readonly Binding[] world = new Binding[76];
        private static readonly Binding[] camera = new Binding[5];
        private static readonly Binding[] effects = new Binding[1];

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void RegisterEvent(uint operation, uint id, IntPtr a, IntPtr b);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int QueryEvent(uint id, ulong guid, out int result);
        private static readonly RegisterEvent register = Register;
        private static readonly QueryEvent query = Query;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_script_events_enable_v1", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr apply, IntPtr read);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void LotEvent(uint id, ulong lot, int value);
        private static readonly LotEvent lotEvent = DispatchLotEvent;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_lot_event_enable_v1", ExactSpelling = true)]
        private static extern int EnableLotEvent(IntPtr callback);

        private static void DispatchLotEvent(uint id, ulong lot, int value)
        {
            try
            {
                object result;
                object[] arguments;
                switch (id)
                {
                    case 13: arguments = new object[] { lot, value != 0 }; break;
                    case 16: arguments = new object[] { lot, value }; break;
                    case 14:
                    case 15:
                    case 45:
                    case 68:
                    case 70: arguments = new object[] { lot }; break;
                    default: return;
                }
                Invoke(world, id, arguments, out result);
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("lot event " + id, lot, error);
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ObjectEvent(uint id, ulong target, ulong lot, int level, int room);
        private static readonly ObjectEvent objectEvent = DispatchObjectEvent;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_object_event_enable_v1", ExactSpelling = true)]
        private static extern int EnableObjectEvent(IntPtr callback);

        private static int objectEventFailures;
        internal static int ObjectEventFailures
        {
            get { return System.Threading.Volatile.Read(ref objectEventFailures); }
        }

        // OnObjectLotUpdate and OnObjectPendingDestruction. The scripts keep
        // GameObject.LotCurrent by these two notifications alone.
        private static void DispatchObjectEvent(uint id, ulong target, ulong lot, int level, int room)
        {
            try
            {
                object result;
                object[] arguments;
                switch (id)
                {
                    case 17: arguments = new object[] { target, lot, level, room }; break;
                    case 19: arguments = new object[] { target, lot }; break;
                    default: return;
                }
                Invoke(world, id, arguments, out result);
            }
            catch (Exception error)
            {
                int count = System.Threading.Interlocked.Increment(ref objectEventFailures);
                ManagedTaskBridge.CallbackFailed("object event " + id, target, error);
                // The total stands in the line of the session's progress.
                if ((count & (count - 1)) != 0)
                    return;
                Console.Error.WriteLine("OBJECT_EVENT_FAILED event=" + id + " object=" + target.ToString("X16")
                    + " lot=" + lot.ToString("X16") + " count=" + count
                    + " exception=" + (error.InnerException ?? error));
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Intersection(ulong owner, ulong other, IntPtr transform);
        private static readonly Intersection intersection = AllowIntersection;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_intersection_enable_v1", ExactSpelling = true)]
        private static extern int EnableIntersection(IntPtr callback);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ToolRegistration(IntPtr token);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ToolNotification(uint kind, uint tool, uint product);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ToolEvent(uint id, ulong target, ulong argument, IntPtr keys);
        private static readonly ToolRegistration toolRegistration = RegisterTool;
        private static readonly ToolNotification toolNotification = NotifyTool;
        private static readonly ToolEvent toolEvent = DispatchTool;
        private static Delegate buildBuy;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_user_tool_callbacks_v1", ExactSpelling = true)]
        private static extern int EnableTools(IntPtr registration, IntPtr notification, IntPtr worldEvent);

        private static void RegisterTool(IntPtr token)
        {
            // The opaque token expires as soon as the P/Invoke returns.
            var handlers = OpaqueReferenceMarshaler.GetInstance(string.Empty);
            var callback = handlers.MarshalNativeToManaged(token) as Delegate;
            lock (world) buildBuy = callback;
        }

        private static void NotifyTool(uint kind, uint tool, uint product)
        {
            Delegate callback;
            lock (world) callback = buildBuy;
            if (callback == null) return;
            try { callback.DynamicInvoke(kind, tool, product); }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("tool notification " + kind, 0, error);
            }
        }

        private static int DispatchTool(uint id, ulong target, ulong argument, IntPtr keys)
        {
            try
            {
                Binding slot;
                lock (world) slot = id < world.Length ? world[id] : null;
                if (slot == null) return 0;
                var handler = slot.Handler;
                var method = handler == null ? slot.Resolve() : handler.Method;
                if (method == null) return 0;
                object[] args;
                switch (id)
                {
                    case 18: case 19:
                        args = new object[] { target, argument }; break;
                    case 21: case 22: case 49: case 51: case 71:
                        args = new object[0]; break;
                    case 23:
                        var pattern = method.GetParameters();
                        if (keys == IntPtr.Zero || pattern.Length != 2) return 0;
                        Type resource = pattern[0].ParameterType;
                        if (resource != pattern[1].ParameterType ||
                            resource.FullName != "Sims3.SimIFace.ResourceKey" || Marshal.SizeOf(resource) != 16) return 0;
                        args = new object[] { Marshal.PtrToStructure(keys, resource),
                            Marshal.PtrToStructure(IntPtr.Add(keys, 16), resource) }; break;
                    case 32: case 65:
                        var parameters = method.GetParameters();
                        if (keys == IntPtr.Zero || parameters.Length != (id == 32 ? 3 : 5)) return 0;
                        Type key = parameters[id == 32 ? 2 : 1].ParameterType;
                        if (key.FullName != "Sims3.SimIFace.ResourceKey" || Marshal.SizeOf(key) != 16) return 0;
                        object first = Marshal.PtrToStructure(keys, key);
                        int units = id == 65 ? Marshal.ReadInt32(keys, 48) : -1;
                        args = id == 32
                            ? new object[] { target, (uint)argument, first }
                            : new object[] { (int)argument, first, Marshal.PtrToStructure(IntPtr.Add(keys, 16), key),
                                Marshal.PtrToStructure(IntPtr.Add(keys, 32), key),
                                units < 0 ? null : Marshal.PtrToStringUni(IntPtr.Add(keys, 52), units) };
                        break;
                    case 34: case 36:
                        if (keys == IntPtr.Zero) return 0;
                        uint slotName = unchecked((uint)Marshal.ReadInt32(keys));
                        args = id == 34 ? new object[] { target, argument, slotName } :
                            new object[] { target, argument, slotName, Marshal.ReadByte(keys, 4) != 0 };
                        break;
                    case 35: case 41: case 42:
                        args = new object[] { target, (uint)argument }; break;
                    case 50:
                        args = new object[] { unchecked((int)argument) }; break;
                    case 63:
                        if (keys == IntPtr.Zero) return 0;
                        var place = new float[3];
                        Marshal.Copy(keys, place, 0, 3);
                        const uint singleBalloon = 1, localizedError = 0;
                        args = new object[] { (uint)argument, singleBalloon, localizedError,
                            Marshal.PtrToStringUni(IntPtr.Add(keys, 16), Marshal.ReadInt32(keys, 12)),
                            place[0], place[1], place[2], target };
                        break;
                    case 66:
                        args = new object[] { (uint)target, (uint)argument }; break;
                    case 67:
                        args = new object[] { target, unchecked((int)argument) }; break;
                    case 25: case 26: case 28: case 37: case 38: case 39: case 40: case 43:
                    case 44: case 47: case 53: case 68:
                        args = new object[] { target }; break;
                    default: return 0;
                }
                object result = handler == null ? method.Invoke(null, args) : handler.DynamicInvoke(args);
                // HandToolAllowPlacement signals refusal by returning an error string.
                if (id == 26) return result == null ? 1 : 0;
                if (id == 49) return result is int ? (int)result : 0;
                if (id == 50 || id == 51 || id == 25 || id == 28 || id == 43 || id == 53)
                    return result is bool && (bool)result ? 1 : 0;
                return 1;
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("world event " + id, target, error);
                return 0;
            }
        }

        private static int AllowIntersection(ulong owner, ulong other, IntPtr transform)
        {
            try
            {
                Binding slot;
                lock (world) slot = world[24];
                if (slot == null || transform == IntPtr.Zero) return 0;
                var handler = slot.Handler;
                var method = handler == null ? slot.Resolve() : handler.Method;
                if (method == null) return 0;
                var parameters = method.GetParameters();
                if (parameters.Length != 3 || parameters[2].ParameterType.FullName != "Sims3.SimIFace.Matrix44"
                    || Marshal.SizeOf(parameters[2].ParameterType) != 64) return 0;
                var args = new object[] { owner, other, Marshal.PtrToStructure(transform, parameters[2].ParameterType) };
                object result = handler == null ? method.Invoke(null, args) : handler.DynamicInvoke(args);
                return result is bool && (bool)result ? 1 : 0;
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("placement overlap", owner, error);
                return 0;
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void VideoStopped(ulong owner);
        private static readonly VideoStopped onVideoStopped = DeliverVideoStopped;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_scene_video_events_v1", ExactSpelling = true)]
        private static extern int EnableVideoStopped(IntPtr sink);

        private static void DeliverVideoStopped(ulong owner)
        {
            try
            {
                const uint videoStopped = 20;
                Notify(videoStopped, () =>
                {
                    var target = new Binding {
                        TypeName = "Sims3.SimIFace.World",
                        MethodName = "OnObjectVideoStopped"
                    };
                    MethodInfo method = target.Resolve();
                    if (method == null) throw new MissingMethodException(target.TypeName, target.MethodName);
                    method.Invoke(null, new object[] { owner });
                }, owner);
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("object video stopped", owner, error);
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void EffectFinished(ulong effect);
        private static readonly EffectFinished onEffectFinished = DeliverEffectFinished;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_swarm_finished_enable_v1", ExactSpelling = true)]
        private static extern int EnableEffectFinished(IntPtr sink);

        private static void DeliverEffectFinished(ulong effect)
        {
            try
            {
                object result;
                Invoke(effects, 0, new object[] { effect }, out result);
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("effect finished", effect, error);
            }
        }

        internal static void Enable()
        {
            if (EnableEffectFinished(Marshal.GetFunctionPointerForDelegate(onEffectFinished)) != 1)
                throw new InvalidOperationException("Unable to bind effect completion.");
            if (EnableVideoStopped(Marshal.GetFunctionPointerForDelegate(onVideoStopped)) != 1)
                throw new InvalidOperationException("Unable to bind object video completion.");
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(register), Marshal.GetFunctionPointerForDelegate(query)) != 1)
                throw new InvalidOperationException("Unable to bind world events.");
            if (EnableLotEvent(Marshal.GetFunctionPointerForDelegate(lotEvent)) != 1)
                throw new InvalidOperationException("Unable to bind lot events.");
            if (EnableObjectEvent(Marshal.GetFunctionPointerForDelegate(objectEvent)) != 1)
                throw new InvalidOperationException("Unable to bind object events.");
            if (EnableIntersection(Marshal.GetFunctionPointerForDelegate(intersection)) != 1)
                throw new InvalidOperationException("Unable to bind the placement callback.");
            if (EnableTools(Marshal.GetFunctionPointerForDelegate(toolRegistration),
                Marshal.GetFunctionPointerForDelegate(toolNotification),
                Marshal.GetFunctionPointerForDelegate(toolEvent)) != 1)
                throw new InvalidOperationException("Unable to bind the build/buy callbacks.");
        }

        // Replace a snapshot. Script code may register or remove handlers
        // from inside the notification currently being delivered.
        private static void Register(uint operation, uint id, IntPtr a, IntPtr b)
        {
            try
            {
                if (operation == 2)
                {
                    if (id < camera.Length)
                        lock (camera) camera[id] = new Binding { TypeName = Marshal.PtrToStringUni(a),
                            MethodName = Marshal.PtrToStringUni(b) };
                    return;
                }
                if (operation == 3)
                {
                    if (id < effects.Length)
                        lock (effects) effects[id] = new Binding { TypeName = Marshal.PtrToStringUni(a),
                            MethodName = Marshal.PtrToStringUni(b) };
                    return;
                }
                if (operation > 1 || id >= world.Length) return;
                lock (world)
                {
                    var binding = world[id] ?? new Binding();
                    var next = operation == 0
                        ? new Binding { TypeName = Marshal.PtrToStringUni(a), MethodName = Marshal.PtrToStringUni(b),
                            Handler = binding.Handler }
                        : new Binding { TypeName = binding.TypeName, MethodName = binding.MethodName,
                            Handler = (Delegate)OpaqueReferenceMarshaler.GetInstance(string.Empty).MarshalNativeToManaged(a) };
                    if (id == 57 || id == 59)
                    {
                        Delegate callback = next.Handler;
                        if (callback == null)
                            callback = RouteLockBridge.BindRouteMethod(id, next.Resolve());
                        RouteLockBridge.TryRegisterRouteCallback(id, callback);
                    }
                    world[id] = next;
                }
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("World event registration failed. " + error.Message);
            }
        }

        internal static bool Camera(uint id, params object[] args)
        {
            object result;
            return Invoke(camera, id, args, out result);
        }

        internal static bool World(uint id, out object result, params object[] args)
        {
            return Invoke(world, id, args, out result);
        }

        private static bool Invoke(Binding[] events, uint id, object[] args, out object result)
        {
            result = null;
            Binding slot;
            lock (events) slot = id < events.Length ? events[id] : null;
            if (slot == null) return false;
            if (slot.Handler != null)
                result = slot.Handler.DynamicInvoke(args);
            else
            {
                MethodInfo method = slot.Resolve();
                if (method != null) result = method.Invoke(null, args);
            }
            return true;
        }

        internal static void Notify(uint id, Action original, params object[] args)
        {
            object result;
            if (!Invoke(world, id, args, out result)) original();
        }

        private static int Query(uint id, ulong guid, out int result)
        {
            result = 0;
            try
            {
                object value;
                if (!Invoke(world, id, new object[] { guid }, out value)) return 0;
                if (value is bool) result = (bool)value ? 1 : 0;
                else if (value is int) result = (int)value;
                else return 0;
                return 1;
            }
            catch (Exception error)
            {
                return ManagedTaskBridge.CallbackStatus("world query " + id, guid, error, 0);
            }
        }
    }
}
