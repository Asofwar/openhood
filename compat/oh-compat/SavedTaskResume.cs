using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Turns saved task contexts into stacks that continue on their worker.</summary>
    public static class SavedTaskResume
    {
        private const string NativeModule = "OpenHoodTaskBridge";
        private const int NoSleep = -1;
        private const int ForceReset = -3;
        private static readonly Dictionary<ulong, Resume> pending = new Dictionary<ulong, Resume>();
        private static int continued;
        private static int accepted;
        private static int rejected;
        private static readonly List<string> rejections = new List<string>();

        private sealed class Resume
        {
            internal readonly object Proxy;
            internal readonly SavedTaskStack Stack;
            internal readonly long Deadline;

            internal Resume(object proxy, SavedTaskStack stack, long deadline)
            {
                Proxy = proxy;
                Stack = stack;
                Deadline = deadline;
            }
        }

        [DllImport(NativeModule, EntryPoint = "oh_task_restore_resume", ExactSpelling = true)]
        private static extern int ScheduleResume(ulong id, uint remainingTicks);

        internal static bool Enabled
        {
            get { return SavedTaskRewrite.IsEnabled; }
        }

        /// <summary>Stacks that entered their continuation on their saved deadline, or after a wake.</summary>
        internal static int Continued
        {
            get { return Volatile.Read(ref continued); }
        }

        internal static int Accepted
        {
            get { return Volatile.Read(ref accepted); }
        }

        internal static int Rejected
        {
            get { return Volatile.Read(ref rejected); }
        }

        /// <summary>The reason each rejected stack starts from its entry, with its GUID.</summary>
        internal static string[] Rejections()
        {
            lock (rejections)
                return rejections.ToArray();
        }

        /// <summary>Commits a saved stack after the original reference patch.</summary>
        public static bool TryRestore(object savedContext, ulong id)
        {
            if (!Enabled || savedContext == null || id == 0)
                return false;
            ulong loader = ManagedTaskBridge.CurrentTask();
            if ((loader == 0 && !ManagedTaskBridge.IsInitialRestore(id)) || loader == id)
                return false;

            string reason;
            int ticks;
            object proxy;
            var stack = Prepare(savedContext, id, out ticks, out proxy, out reason);
            if (stack == null)
            {
                Interlocked.Increment(ref rejected);
                lock (rejections)
                    rejections.Add(id.ToString("X16") + " " + reason);
                // A running worker waits for its restore; it wakes and takes the stock reset.
                if (loader != 0)
                    StartFresh(id);
                return false;
            }

            lock (pending)
            {
                if (pending.ContainsKey(id))
                    return false;
                // A parked stack keeps waiting for the wake that the saved code expects.
                bool parked = ticks < NoSleep;
                int remaining = ticks == NoSleep ? 0 : ticks;
                long deadline = parked ? -1 : checked(ManagedTaskBridge.Now() + remaining);
                pending.Add(id, new Resume(proxy, stack, deadline));
                bool scheduled = false;
                try
                {
                    scheduled = parked || ScheduleResume(id, (uint)remaining) == 1;
                    if (scheduled)
                        Interlocked.Increment(ref accepted);
                    return scheduled;
                }
                finally
                {
                    if (!scheduled)
                        pending.Remove(id);
                }
            }
        }

        /// <summary>Runs a committed stack, or the default action of a worker without one.</summary>
        public static void RunInitial(ulong id, Action start)
        {
            var resume = Take(id, null);
            if (resume == null)
                start();
            else
                resume.Stack.Run();
        }

        /// <summary>Continues a committed stack in place of the reset that follows a restore request.</summary>
        public static bool RunCommitted(object proxy)
        {
            var resume = Take(ManagedTaskBridge.CurrentTask(), proxy);
            if (resume == null)
                return false;
            resume.Stack.Run();
            return true;
        }

        /// <summary>Queues a worker whose saved stack was rejected to start from its entry.</summary>
        internal static bool StartFresh(ulong id)
        {
            return ScheduleResume(id, 0) == 1;
        }

        internal static bool IsScheduled(ulong id)
        {
            lock (pending)
                return pending.ContainsKey(id);
        }

        internal static void Discard(ulong id)
        {
            lock (pending)
                pending.Remove(id);
        }

        private static Resume Take(ulong id, object proxy)
        {
            lock (pending)
            {
                Resume resume;
                if (id == 0 || !pending.TryGetValue(id, out resume)
                    || (proxy != null && !ReferenceEquals(resume.Proxy, proxy)))
                    return null;
                pending.Remove(id);
                if (resume.Deadline < 0 || ManagedTaskBridge.Now() == resume.Deadline)
                    Interlocked.Increment(ref continued);
                return resume;
            }
        }

        private static SavedTaskStack Prepare(object savedContext, ulong id, out int ticks, out object proxy,
            out string reason)
        {
            ticks = 0;
            proxy = null;
            object task = BootTrace.ReadField(savedContext, "mTaskContext");
            var frames = task == null ? null : BootTrace.ReadField(task, "mFrames") as Array;
            object sleep = task == null ? null : BootTrace.ReadField(task, "mSleepTicks");
            var data = BootTrace.ReadField(savedContext, "mFieldData") as object[][];
            if (frames == null || frames.Length == 0 || !(sleep is int) || data == null || data.Length != frames.Length)
            {
                reason = "incomplete context";
                return null;
            }
            ticks = (int)sleep;
            if (ticks == ForceReset)
            {
                reason = "saved for reset";
                return null;
            }
            if (BootTrace.ReadField(savedContext, "mNativeYieldingCall") != null
                || BootTrace.ReadField(task, "mYieldCallback") != null
                || SavedWord(BootTrace.ReadField(task, "mNativeYieldCall")) != 0
                || !Equals(BootTrace.ReadField(task, "mYieldedMethodHandle"), default(RuntimeMethodHandle)))
            {
                reason = "waiting in a native yielding call";
                return null;
            }

            var list = new List<SavedTaskFrame>(frames.Length);
            for (int index = 0; index < frames.Length; ++index)
            {
                object frame = frames.GetValue(index);
                object thisObject = BootTrace.ReadField(frame, "mThisObj");
                var method = ResolveMethod(BootTrace.ReadField(frame, "mMethodHandle"), thisObject);
                // The stock reader already zeroes the handle of a method whose body checksum changed.
                if (method == null)
                {
                    reason = "frame " + index + " has no method";
                    return null;
                }
                if (BootTrace.ReadField(frame, "mFields") != null)
                {
                    reason = "frame " + index + " has field descriptions";
                    return null;
                }
                object word = BootTrace.ReadField(frame, "mIPOffset");
                list.Add(new SavedTaskFrame(method, SavedWord(word), thisObject,
                    Convert(data[index]), Convert(BootTrace.ReadField(frame, "mEvalStack") as object[])));
            }

            proxy = list[0].This;
            if (proxy == null || proxy.GetType().FullName != "ScriptCore.ScriptProxy"
                || !Equals(BootTrace.ReadField(proxy.GetType().GetProperty("ObjectId").GetValue(proxy, null), "mValue"), id))
            {
                reason = "the entry frame does not belong to the restored proxy";
                return null;
            }
            return SavedTaskStack.Create(list, SavedTaskLayout.Find, out reason);
        }

        /// <summary>Reads a saved 32-bit field whatever its declared signedness.</summary>
        private static uint SavedWord(object value)
        {
            if (value is uint)
                return (uint)value;
            if (value is int)
                return unchecked((uint)(int)value);
            return 0;
        }

        private static MethodBase ResolveMethod(object value, object thisObject)
        {
            if (!(value is RuntimeMethodHandle))
                return null;
            var handle = (RuntimeMethodHandle)value;
            if (handle.Value == IntPtr.Zero)
                return null;
            try
            {
                return MethodBase.GetMethodFromHandle(handle);
            }
            catch (ArgumentException)
            {
                // A method of a generic type needs the instantiation of its receiver.
            }
            for (Type type = thisObject == null ? null : thisObject.GetType(); type != null; type = type.BaseType)
            {
                if (!type.IsGenericType)
                    continue;
                try
                {
                    return MethodBase.GetMethodFromHandle(handle, type.TypeHandle);
                }
                catch (ArgumentException) { }
            }
            return null;
        }

        /// <summary>Copies saved values and replaces saved slot references.</summary>
        private static object[] Convert(object[] values)
        {
            if (values == null)
                return null;
            var result = new object[values.Length];
            for (int index = 0; index < values.Length; ++index)
            {
                object value = values[index];
                if (value != null && value.GetType().FullName == "ScriptCore.TaskFieldReference")
                    value = new SavedTaskReference((int)BootTrace.ReadField(value, "mFrameIndex"),
                        (int)BootTrace.ReadField(value, "mFieldIndex"));
                result[index] = value;
            }
            return result;
        }
    }
}
