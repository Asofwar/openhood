using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    internal static class SacsEventBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Sink(uint queue, uint type, uint subtype, uint id, IntPtr message, int length);
        private static readonly Sink sink = Dispatch;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int QueueRegistration(uint queue, IntPtr callback);
        private static readonly QueueRegistration registerQueue = RegisterQueue;
        // The script's EventQueue owns the delegate. A strong reference here
        // would keep the queue and its StateMachineClient alive, and only
        // their finalizers release an abandoned queue and driver.
        private static readonly Dictionary<uint, WeakReference> queues = new Dictionary<uint, WeakReference>();

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int AcquisitionSink(IntPtr callback, ulong task, uint result);
        private static readonly AcquisitionSink acquired = DispatchAcquisition;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_sacs_enable_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr registration, IntPtr delivery);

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
                return ManagedTaskBridge.CallbackStatus("clip list", task, error, 0);
            }
        }

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(registerQueue),
                Marshal.GetFunctionPointerForDelegate(sink)) != 1)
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
                return ManagedTaskBridge.CallbackStatus("SACS driver result", task, error, 0);
            }
        }

        // Called with the borrowed interface of the import, or with null when
        // the queue is released, which can happen on the finalizer thread.
        private static int RegisterQueue(uint queue, IntPtr address)
        {
            try
            {
                var callback = address == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(address);
                lock (queues)
                {
                    if (callback == null)
                        queues.Remove(queue);
                    else
                        queues[queue] = new WeakReference(callback);
                }
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to register an event queue. " + error);
                return 0;
            }
        }

        private static int Dispatch(uint queue, uint type, uint subtype, uint id, IntPtr message, int length)
        {
            if (length < 0 || (length != 0 && message == IntPtr.Zero))
                return 0;
            try
            {
                WeakReference entry;
                lock (queues)
                    queues.TryGetValue(queue, out entry);
                // A released or collected queue has no reader left.
                var target = entry == null ? null : (Delegate)entry.Target;
                if (target == null)
                    return 1;
                string text = length == 0 ? string.Empty : Marshal.PtrToStringUni(message, length);
                ManagedTaskBridge.EnterCallback();
                try { target.DynamicInvoke(type, subtype, id, text); }
                finally { ManagedTaskBridge.LeaveCallback(); }
                return 1;
            }
            catch (Exception error)
            {
                if (ScriptFailures.NoteEventYield(type, subtype, id, error))
                    return ManagedTaskBridge.ScriptFault;
                return ManagedTaskBridge.CallbackStatus("SACS event " + type, id, error, 0);
            }
        }
    }
}
