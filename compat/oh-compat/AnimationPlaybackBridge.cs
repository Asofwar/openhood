using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Keep the installed animation callback alive after the P/Invoke returns.</summary>
    internal static class AnimationPlaybackBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Registration(IntPtr callback);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Completion(ulong owner);

        private static readonly Registration register = Register;
        private static readonly Completion deliver = Deliver;
        private static volatile Delegate finished;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int LookRegistration(uint task, IntPtr callback);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int LookDelivery(uint task, int kind);
        private static readonly LookRegistration registerLook = RegisterLook;
        private static readonly LookDelivery deliverLook = DeliverLook;
        // ScriptCore owns each delegate. A strong reference here would keep
        // the target and its finalizable task alive after the script drops it.
        private static readonly Dictionary<uint, WeakReference> lookHandlers =
            new Dictionary<uint, WeakReference>();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_animation_enable_look_at", ExactSpelling = true)]
        private static extern int EnableLook(IntPtr registration, IntPtr delivery);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_animation_enable_finished", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr registration, IntPtr completion);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(register),
                Marshal.GetFunctionPointerForDelegate(deliver)) != 1)
                throw new InvalidOperationException("Unable to bind animation completion.");
            if (EnableLook(Marshal.GetFunctionPointerForDelegate(registerLook),
                Marshal.GetFunctionPointerForDelegate(deliverLook)) != 1)
                throw new InvalidOperationException("Unable to bind look-at events.");
        }

        private static int Register(IntPtr address)
        {
            try
            {
                finished = address == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(address);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Animation callback registration failed: " + error);
                return 0;
            }
        }

        private static int RegisterLook(uint task, IntPtr address)
        {
            try
            {
                Delegate callback = address == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(address);
                lock (lookHandlers)
                {
                    if (callback == null)
                        lookHandlers.Remove(task);
                    else
                        lookHandlers[task] = new WeakReference(callback);
                }
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Look-at registration failed: " + error);
                return 0;
            }
        }

        private static int DeliverLook(uint task, int kind)
        {
            try
            {
                Delegate callback;
                lock (lookHandlers)
                {
                    WeakReference handler;
                    if (!lookHandlers.TryGetValue(task, out handler))
                        return 1;
                    callback = handler.Target as Delegate;
                    if (callback == null)
                    {
                        lookHandlers.Remove(task);
                        return 1;
                    }
                }
                Type type = callback.GetType().GetMethod("Invoke").GetParameters()[0].ParameterType;
                callback.DynamicInvoke(type.IsEnum ? Enum.ToObject(type, kind) : kind);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Look-at event failed for " + task.ToString("X8") + ": " + error);
                return 0;
            }
        }

        private static int Deliver(ulong owner)
        {
            try
            {
                Delegate callback = finished;
                if (callback != null)
                    callback.DynamicInvoke(owner);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Animation callback failed for " + owner.ToString("X16") + ": " + error);
                return 0;
            }
        }
    }
}
