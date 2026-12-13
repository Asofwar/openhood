using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Root an individual model-ready delegate across asynchronous asset work.</summary>
    internal static class CasModelBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr RetainCallback(IntPtr borrowed);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int FinishCallback(IntPtr token, ulong owner, int invoke);

        private static readonly RetainCallback retain = Retain;
        private static readonly FinishCallback finish = Finish;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_cas_enable_swaps", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr acquire, IntPtr release);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(retain),
                Marshal.GetFunctionPointerForDelegate(finish)) != 1)
                throw new InvalidOperationException("Cannot register the model swap callbacks.");
        }

        private static IntPtr Retain(IntPtr borrowed)
        {
            try
            {
                if (borrowed == IntPtr.Zero)
                    return IntPtr.Zero;
                var callback = (Delegate)Marshal.GetObjectForIUnknown(borrowed);
                return GCHandle.ToIntPtr(GCHandle.Alloc(callback));
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Cannot retain model swap callback: " + error);
                return IntPtr.Zero;
            }
        }

        private static int Finish(IntPtr token, ulong owner, int invoke)
        {
            try
            {
                var handle = GCHandle.FromIntPtr(token);
                var callback = (Delegate)handle.Target;
                handle.Free();
                if (invoke != 0)
                    callback.DynamicInvoke(owner);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Model swap callback failed for " + owner.ToString("X16") + ": " + error);
                return 0;
            }
        }
    }
}
