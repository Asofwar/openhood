using System;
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

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_animation_enable_finished", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr registration, IntPtr completion);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(register),
                Marshal.GetFunctionPointerForDelegate(deliver)) != 1)
                throw new InvalidOperationException("Unable to bind animation completion.");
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
