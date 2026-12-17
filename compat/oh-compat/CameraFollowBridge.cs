using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Reports native camera target, map mode and zoom changes to SimIFace.</summary>
    internal static class CameraFollowBridge
    {
        private static readonly FollowSink sink = Deliver;
        private static readonly MapSink mapSink = DeliverMap;
        private static Action<ulong, bool> notify;
        private static Action<bool> mapView;
        private static Action<bool> atMaxZoom;

        // DeliverMap result for a handler whose script threw, apart from a failed binding.
        private const int ScriptFault = -2;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void FollowSink(ulong owner, uint enabled);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int MapSink(uint kind, uint enabled);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_camera_enable_follow_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_camera_enable_map_events", ExactSpelling = true)]
        private static extern int EnableMapNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to bind the camera follow callback.");
            if (EnableMapNative(Marshal.GetFunctionPointerForDelegate(mapSink)) != 1)
                throw new InvalidOperationException("Unable to bind the camera map callback.");
        }

        private static Delegate Bind(string callback, Type delegateType, params Type[] parameters)
        {
            const string controller = "Sims3.SimIFace.CameraController";
            foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type type = assembly.GetType(controller, false);
                if (type == null)
                    continue;
                MethodInfo method = type.GetMethod(callback, BindingFlags.Static |
                    BindingFlags.Public | BindingFlags.NonPublic, null, parameters, null);
                if (method != null)
                    return Delegate.CreateDelegate(delegateType, method);
            }
            throw new MissingMethodException(controller, callback);
        }

        private static int DeliverMap(uint kind, uint enabled)
        {
            try
            {
                if (kind == 1 || kind == 2)
                {
                    if (!WorldEventBridge.Camera(kind, enabled))
                    {
                        var name = kind == 1 ? "OnCameraFlyThroughFinished" : "OnCameraControllerSwitch";
                        var callback = (Action<uint>)Bind(name, typeof(Action<uint>), typeof(uint));
                        Run(() => callback(enabled));
                    }
                    return 1;
                }
                if ((kind == 3 || kind == 4) && WorldEventBridge.Camera(kind, enabled != 0))
                    return 1;
                switch (kind)
                {
                    case 3:
                        if (mapView == null)
                            mapView = (Action<bool>)Bind("OnCameraMapViewEnabled", typeof(Action<bool>), typeof(bool));
                        Run(() => mapView(enabled != 0));
                        break;
                    case 4:
                        if (atMaxZoom == null)
                            atMaxZoom = (Action<bool>)Bind("OnCameraAtMaxZoom", typeof(Action<bool>), typeof(bool));
                        Run(() => atMaxZoom(enabled != 0));
                        break;
                    default:
                        throw new ArgumentOutOfRangeException("kind");
                }
                return 1;
            }
            catch (TargetInvocationException error)
            {
                // The script handler threw after a successful delivery.
                Console.Error.WriteLine("Camera callback " + kind + " failed in script: "
                    + (error.InnerException ?? error));
                return ScriptFault;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Camera callback " + kind + " failed: " + error);
                return 0;
            }
        }

        // Mark a fault raised by the script, as DynamicInvoke does for bound handlers.
        private static void Run(Action call)
        {
            try
            {
                call();
            }
            catch (Exception error)
            {
                throw new TargetInvocationException(error);
            }
        }

        private static void Deliver(ulong owner, uint enabled)
        {
            try
            {
                if (WorldEventBridge.Camera(0, owner, enabled != 0)) return;
                if (notify == null)
                    notify = (Action<ulong, bool>)Bind("OnCameraFollowEnabled",
                        typeof(Action<ulong, bool>), typeof(ulong), typeof(bool));
                notify(owner, enabled != 0);
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Camera follow callback failed for object " +
                    owner.ToString("X16") + ": " + error);
            }
        }
    }
}
