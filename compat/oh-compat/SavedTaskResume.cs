using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Supplies the live value for a checked original managed continuation.</summary>
    public static class SavedTaskResume
    {
        private const string NativeModule = "OpenHoodTaskBridge";
        private static readonly Dictionary<ulong, Resume> pending = new Dictionary<ulong, Resume>();
        private static int continued;

        private sealed class Resume
        {
            internal readonly object Proxy;
            internal readonly object Pet;
            internal readonly object Date;
            internal readonly long Deadline;

            internal Resume(object proxy, object pet, object date, long deadline)
            {
                Proxy = proxy;
                Pet = pet;
                Date = date;
                Deadline = deadline;
            }
        }

        [DllImport(NativeModule, EntryPoint = "oh_task_restore_resume", ExactSpelling = true)]
        private static extern int ScheduleResume(ulong id, uint remainingTicks);

        internal static readonly bool Enabled =
            Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_TASKS") == "1";

        internal static int Continued
        {
            get { return Volatile.Read(ref continued); }
        }

        /// <summary>Commits a supported saved continuation after the original reference patch.</summary>
        public static bool TryRestoreMinorPet(object savedContext, ulong id)
        {
            ulong loader = ManagedTaskBridge.CurrentTask();
            if (savedContext == null || id == 0 || loader == 0 || loader == id)
                return false;

            object task = BootTrace.ReadField(savedContext, "mTaskContext");
            object ticks = BootTrace.ReadField(task, "mSleepTicks");
            var frames = BootTrace.ReadField(task, "mFrames") as Array;
            if (!(ticks is int) || (int)ticks < 0 || !BootTrace.IsMinorPetStack(frames)
                || BootTrace.ReadField(savedContext, "mNativeYieldingCall") != null
                || BootTrace.ReadField(task, "mYieldCallback") != null
                || !Equals(BootTrace.ReadField(task, "mNativeYieldCall"), 0u)
                || !Equals(BootTrace.ReadField(task, "mYieldedMethodHandle"), default(RuntimeMethodHandle)))
                return false;

            for (int index = 0; index < frames.Length; ++index)
            {
                object frame = frames.GetValue(index);
                if (BootTrace.ReadField(frame, "mFields") != null
                    || BootTrace.ReadField(frame, "mEvalStack") != null
                    || !Equals(BootTrace.ReadField(frame, "mSPOffset"), 0u)
                    || !Equals(BootTrace.ReadField(frame, "mVTSPOffset"), 0u)
                    || !Equals(BootTrace.ReadField(frame, "mRetValOffset"), index == 0 ? 0u : 8u)
                    || !Equals(BootTrace.ReadField(frame, "mArgsOffset"), index == 1 ? 8u : 0u))
                    return false;
            }

            object proxy = BootTrace.ReadField(frames.GetValue(0), "mThisObj");
            object pet = BootTrace.ReadField(frames.GetValue(1), "mThisObj");
            if (proxy == null || pet == null || proxy.GetType().FullName != "ScriptCore.ScriptProxy"
                || BootTrace.ReadField(frames.GetValue(2), "mThisObj") != null
                || !ReferenceEquals(proxy.GetType().GetProperty("Target").GetValue(proxy, null), pet)
                || !Equals(BootTrace.ReadField(proxy.GetType().GetProperty("ObjectId").GetValue(proxy, null),
                    "mValue"), id))
                return false;

            var data = BootTrace.ReadField(savedContext, "mFieldData") as object[][];
            if (data == null || data.Length != 3 || !HasTwoFields(data[0]) || !HasTwoFields(data[1])
                || !HasTwoFields(data[2]) || data[0][0] != null || data[0][1] != null
                || !(data[2][0] is float) || !(data[2][1] is uint))
                return false;
            object date = data[1][0];
            object state = data[1][1];
            var method = System.Reflection.MethodBase.GetMethodFromHandle(
                (RuntimeMethodHandle)BootTrace.ReadField(frames.GetValue(1), "mMethodHandle"));
            var locals = method.GetMethodBody().LocalVariables;
            if (date == null || state == null || locals.Count < 2
                || date.GetType() != locals[0].LocalType || state.GetType() != locals[1].LocalType)
                return false;

            lock (pending)
            {
                if (pending.ContainsKey(id))
                    return false;
                long deadline = checked(ManagedTaskBridge.Now() + (int)ticks);
                pending.Add(id, new Resume(proxy, pet, date, deadline));
                bool scheduled = false;
                try
                {
                    scheduled = ScheduleResume(id, (uint)(int)ticks) == 1;
                    return scheduled;
                }
                finally
                {
                    if (!scheduled)
                        pending.Remove(id);
                }
            }
        }

        /// <summary>Allows the restored worker to return from its request without performing a reset.</summary>
        public static bool HasCommittedResume(object proxy)
        {
            ulong id = ManagedTaskBridge.CurrentTask();
            lock (pending)
            {
                Resume resume;
                return pending.TryGetValue(id, out resume) && ReferenceEquals(resume.Proxy, proxy);
            }
        }

        /// <summary>Consumes the saved local before entering the original continuation.</summary>
        public static object TakeMinorPetDate(object pet)
        {
            ulong id = ManagedTaskBridge.CurrentTask();
            lock (pending)
            {
                Resume resume;
                if (!pending.TryGetValue(id, out resume) || !ReferenceEquals(resume.Pet, pet))
                    return null;
                pending.Remove(id);
                if (ManagedTaskBridge.Now() == resume.Deadline)
                    Interlocked.Increment(ref continued);
                return resume.Date;
            }
        }

        internal static void Discard(ulong id)
        {
            lock (pending)
                pending.Remove(id);
        }

        private static bool HasTwoFields(object[] fields)
        {
            return fields != null && fields.Length == 2;
        }
    }
}
