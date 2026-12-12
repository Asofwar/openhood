using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Reports changes of the native scene camera's target to SimIFace.</summary>
    internal static class CameraFollowBridge
    {
        private static readonly FollowSink sink = Deliver;
        private static Action<ulong, bool> notify;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void FollowSink(ulong owner, uint enabled);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_camera_enable_follow_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to bind the camera follow callback.");
        }

        private static void Deliver(ulong owner, uint enabled)
        {
            try
            {
                if (notify == null)
                {
                    const string controller = "Sims3.SimIFace.CameraController";
                    const string callback = "OnCameraFollowEnabled";
                    foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies())
                    {
                        Type type = assembly.GetType(controller, false);
                        if (type == null)
                            continue;
                        MethodInfo method = type.GetMethod(callback, BindingFlags.Static |
                            BindingFlags.Public | BindingFlags.NonPublic, null,
                            new Type[] { typeof(ulong), typeof(bool) }, null);
                        if (method == null)
                            continue;
                        notify = (Action<ulong, bool>)Delegate.CreateDelegate(typeof(Action<ulong, bool>), method);
                        break;
                    }
                    if (notify == null)
                        throw new MissingMethodException(controller, callback);
                }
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
