using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Deliver model, scene and part-clear results to the requesting scripts.</summary>
    internal static class CasModelBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr RetainCallback(IntPtr borrowed);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int FinishCallback(IntPtr token, ulong owner, int invoke);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ClearCallback(IntPtr callback, ulong task);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int SceneCallback(IntPtr callback, ulong task, int success);

        private static readonly RetainCallback retain = Retain;
        private static readonly FinishCallback finish = Finish;
        private static readonly ClearCallback cleared = Cleared;
        private static readonly SceneCallback scene = DeliverBoolean;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_cas_enable_swaps", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr acquire, IntPtr release);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_cas_enable_clear_parts", ExactSpelling = true)]
        private static extern int EnableClear(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_cas_enable_scene", ExactSpelling = true)]
        private static extern int EnableScene(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(retain),
                Marshal.GetFunctionPointerForDelegate(finish)) != 1)
                throw new InvalidOperationException("Cannot register the model swap callbacks.");
            if (EnableClear(Marshal.GetFunctionPointerForDelegate(cleared)) != 1)
                throw new InvalidOperationException("Cannot register the builder clear callback.");
            if (EnableScene(Marshal.GetFunctionPointerForDelegate(scene)) != 1)
                throw new InvalidOperationException("Cannot register the scene initialization callback.");
        }

        private static int Cleared(IntPtr callback, ulong task)
        {
            return DeliverBoolean(callback, task, 0);
        }

        private static int DeliverBoolean(IntPtr callback, ulong task, int success)
        {
            if (callback == IntPtr.Zero)
                return 0;
            try
            {
                const int boolean = 4;
                var target = (Delegate)Marshal.GetObjectForIUnknown(callback);
                if (success < 0)
                    target.DynamicInvoke(task, null, 0, false);
                else
                    target.DynamicInvoke(task, success != 0, boolean, false);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Cannot deliver script task result. " + error);
                return 0;
            }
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
