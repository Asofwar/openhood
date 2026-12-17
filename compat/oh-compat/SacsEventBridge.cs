using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // EventQueue owns the private delegate type, so preserve the original
    // target and signature through its COM callable wrapper.
    internal static class SacsEventBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Sink(IntPtr callback, uint type, uint subtype, uint id, IntPtr message, int length);
        private static readonly Sink sink = Dispatch;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int AcquisitionSink(IntPtr callback, ulong task, uint result);
        private static readonly AcquisitionSink acquired = DispatchAcquisition;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_sacs_enable_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_sacs_enable_acquisition", ExactSpelling = true)]
        private static extern int EnableAcquisition(IntPtr callback);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ClipSink(IntPtr callback, ulong task, IntPtr handle);
        private static readonly ClipSink clipSink = DispatchClip;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_sacs_enable_clip_info", ExactSpelling = true)]
        private static extern int EnableClips(IntPtr callback);

        private static int DispatchClip(IntPtr callback, ulong task, IntPtr handle)
        {
            if (callback == IntPtr.Zero)
                return 0;
            try
            {
                const int pointer = 6;
                var target = (Delegate)Marshal.GetObjectForIUnknown(callback);
                target.DynamicInvoke(task, handle, pointer, false);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to deliver a clip list. " + error);
                return 0;
            }
        }

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the SACS event bridge.");
            if (EnableAcquisition(Marshal.GetFunctionPointerForDelegate(acquired)) != 1)
                throw new InvalidOperationException("Unable to initialize SACS driver acquisition.");
            if (EnableClips(Marshal.GetFunctionPointerForDelegate(clipSink)) != 1)
                throw new InvalidOperationException("Unable to initialize SACS clip snapshots.");
        }

        private static int DispatchAcquisition(IntPtr callback, ulong task, uint result)
        {
            if (callback == IntPtr.Zero)
                return 0;
            try
            {
                // CallbackObject indexes boxed results by the caller's task ID.
                const int uint32 = 3;
                var target = (Delegate)Marshal.GetObjectForIUnknown(callback);
                target.DynamicInvoke(task, result, uint32, false);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to deliver SACS driver result. " + error);
                return 0;
            }
        }

        private static int Dispatch(IntPtr callback, uint type, uint subtype, uint id, IntPtr message, int length)
        {
            if (callback == IntPtr.Zero || length < 0 || (length != 0 && message == IntPtr.Zero))
                return 0;
            try
            {
                var target = (Delegate)Marshal.GetObjectForIUnknown(callback);
                string text = length == 0 ? string.Empty : Marshal.PtrToStringUni(message, length);
                target.DynamicInvoke(type, subtype, id, text);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to deliver SACS event. " + error);
                return 0;
            }
        }
    }
}
