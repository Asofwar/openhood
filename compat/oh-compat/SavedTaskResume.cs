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
        // Methods of generic types that a context names. This runtime does not find them by handle alone.
        private static readonly Dictionary<IntPtr, MethodBase> exported = new Dictionary<IntPtr, MethodBase>();

        internal static RuntimeMethodHandle Export(MethodBase method)
        {
            var handle = method.MethodHandle;
            if (method.DeclaringType != null && method.DeclaringType.IsGenericType)
                lock (exported)
                    exported[handle.Value] = method;
            return handle;
        }

        /// <summary>Finds the method of a frame for the game's save writer.</summary>
        public static MethodBase MethodFromHandle(RuntimeMethodHandle handle)
        {
            return ResolveMethod(handle, null) ?? MethodBase.GetMethodFromHandle(handle);
        }

        private const string NativeModule = "OpenHoodTaskBridge";
        private const int NoSleep = -1;
        private const int ForceReset = -3;
        private static readonly Dictionary<ulong, Resume> pending = new Dictionary<ulong, Resume>();
        private static int continued;
        private static int accepted;
        private static int rejected;
        private static long nextCheck = long.MaxValue;
        private static readonly List<string> rejections = new List<string>();

        private sealed class Resume
        {
            internal readonly object Proxy;
            internal SavedTaskStack Stack;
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

        /// <summary>The reason for each rejected stack, with its GUID.</summary>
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
                // The original loader wakes a waiting proxy when restoration returns false.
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
                    int status = parked ? 1 : ScheduleResume(id, (uint)remaining);
                    if (status < 0 || (loader == 0 && status != 1))
                        throw new InvalidOperationException("Cannot arm the restored timer for " + id.ToString("X16") + ".");
                    scheduled = status == 1;
                    if (scheduled)
                    {
                        Interlocked.Increment(ref accepted);
                        Volatile.Write(ref nextCheck, 0);
                    }
                    return scheduled;
                }
                finally
                {
                    if (!scheduled)
                        pending.Remove(id);
                }
            }
        }

        /// <summary>Continues the stack committed to this worker and its original proxy.</summary>
        public static bool RunCommitted(object proxy)
        {
            var resume = Take(ManagedTaskBridge.CurrentTask(), proxy);
            if (resume == null)
                return false;
            resume.Stack.Run();
            return true;
        }

        internal static bool IsScheduled(ulong id)
        {
            lock (pending)
                return pending.ContainsKey(id);
        }

        internal static SavedTaskFrame[] Snapshot(ulong id)
        {
            lock (pending)
            {
                Resume resume;
                return pending.TryGetValue(id, out resume) ? resume.Stack.Frames : null;
            }
        }

        // A continuation can embed a default value or the address of a by-ref argument.
        // Rebuild those bindings atomically when an installed slot actually changes.
        internal static bool Replace(ulong id, SavedTaskFrame[] expected, int frame, int field, object value)
        {
            lock (pending)
            {
                Resume resume;
                if (!pending.TryGetValue(id, out resume) || resume.Stack.Frames != expected)
                    return false;
                var current = expected[frame];
                object previous = current.Values[field];
                var reference = previous as SavedTaskReference;
                if (ReferenceEquals(previous, value)
                    || (reference != null && reference.SameSlot(value as SavedTaskReference)))
                    return true;
                var values = (object[])current.Values.Clone();
                values[field] = value;
                var frames = (SavedTaskFrame[])expected.Clone();
                frames[frame] = new SavedTaskFrame(current.Method, current.Word, current.This, values, current.Evaluation)
                    { Template = current.Template };
                string reason;
                var replacement = SavedTaskStack.Create(frames, SavedTaskLayout.Find, out reason);
                if (replacement == null)
                    return false;
                resume.Stack = replacement;
                return true;
            }
        }

        // A restored stack already has a suspended call even when the new
        // worker has not taken its first permit. Unwind from that call.
        // A reset enters the stack there. A removal retires it before entry.
        internal static void InterruptBeforeEntry(ulong id, bool entered)
        {
            Resume resume;
            lock (pending)
            {
                if (!pending.TryGetValue(id, out resume))
                    return;
                pending.Remove(id);
                if (entered)
                    Interlocked.Increment(ref continued);
                Volatile.Write(ref nextCheck, 0);
            }
            resume.Stack.Run();
        }

        internal static void Discard(ulong id)
        {
            lock (pending)
                if (pending.Remove(id))
                    Volatile.Write(ref nextCheck, 0);
        }

        /// <summary>Checks a fully drained live pass. Partial activation passes may still have ready workers.</summary>
        internal static string CheckThrough(long through)
        {
            // Most frames have neither a changed stack nor a deadline to check.
            if (through < Volatile.Read(ref nextCheck))
                return null;
            lock (pending)
            {
                long next = long.MaxValue;
                int parked = 0;
                foreach (var pair in pending)
                {
                    long deadline = pair.Value.Deadline;
                    if (deadline < 0)
                        ++parked;
                    else if (deadline <= through)
                        throw MissedDeadline(pair.Key, deadline, through);
                    else
                        next = Math.Min(next, deadline);
                }
                Volatile.Write(ref nextCheck, next);
                return "saved task continuations at tick " + through + " (" + continued + "/" + accepted
                    + " entered, " + (pending.Count - parked) + " on timers, " + parked + " awaiting wake, "
                    + (accepted - continued - pending.Count) + " retired before entry)";
            }
        }

        private static InvalidOperationException MissedDeadline(ulong id, long deadline, long tick)
        {
            return new InvalidOperationException("Saved task " + id.ToString("X16")
                + " missed its deadline " + deadline + " at tick " + tick + ".");
        }

        private static Resume Take(ulong id, object proxy)
        {
            lock (pending)
            {
                Resume resume;
                if (id == 0 || !pending.TryGetValue(id, out resume)
                    || !ReferenceEquals(resume.Proxy, proxy))
                    return null;
                // The scheduler can replace a timer with an earlier explicit wake.
                long tick = ManagedTaskBridge.Now();
                if (resume.Deadline >= 0 && tick > resume.Deadline)
                    throw MissedDeadline(id, resume.Deadline, tick);
                pending.Remove(id);
                Interlocked.Increment(ref continued);
                Volatile.Write(ref nextCheck, 0);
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
                var fields = BootTrace.ReadField(frame, "mFields") as Array;
                if (fields != null && fields.Length != (data[index] == null ? 0 : data[index].Length))
                {
                    reason = "frame " + index + " has inconsistent field descriptions";
                    return null;
                }
                object word = BootTrace.ReadField(frame, "mIPOffset");
                list.Add(new SavedTaskFrame(method, SavedWord(word), thisObject,
                    Convert(data[index]), Convert(BootTrace.ReadField(frame, "mEvalStack") as object[]))
                    { Template = frame });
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

        internal static MethodBase ResolveMethod(object value, object thisObject)
        {
            if (!(value is RuntimeMethodHandle))
                return null;
            var handle = (RuntimeMethodHandle)value;
            if (handle.Value == IntPtr.Zero)
                return null;
            lock (exported)
            {
                MethodBase known;
                if (exported.TryGetValue(handle.Value, out known))
                    return known;
            }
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
