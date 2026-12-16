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

            internal MethodInfo Resolve()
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
                Console.Error.WriteLine("Lot event " + id + " failed. " + error.Message);
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Intersection(ulong owner, ulong other, IntPtr transform);
        private static readonly Intersection intersection = AllowIntersection;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_intersection_enable_v1", ExactSpelling = true)]
        private static extern int EnableIntersection(IntPtr callback);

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
                Console.Error.WriteLine("Intersection callback failed. " + error.Message);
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
                Console.Error.WriteLine("Object video completion callback failed. " + error);
            }
        }

        internal static void Enable()
        {
            if (EnableVideoStopped(Marshal.GetFunctionPointerForDelegate(onVideoStopped)) != 1)
                throw new InvalidOperationException("Unable to bind object video completion.");
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(register), Marshal.GetFunctionPointerForDelegate(query)) != 1)
                throw new InvalidOperationException("Unable to bind world events.");
            if (EnableLotEvent(Marshal.GetFunctionPointerForDelegate(lotEvent)) != 1)
                throw new InvalidOperationException("Unable to bind lot events.");
            if (EnableIntersection(Marshal.GetFunctionPointerForDelegate(intersection)) != 1)
                throw new InvalidOperationException("Unable to bind the placement callback.");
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
                if (!Invoke(world, id, new object[] { guid }, out value) || !(value is int)) return 0;
                result = (int)value;
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("World query failed. " + error.Message);
                return 0;
            }
        }
    }
}
