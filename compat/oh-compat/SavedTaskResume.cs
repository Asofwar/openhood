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
        private static int simContinued;

        private sealed class Resume
        {
            internal readonly object Proxy;
            internal readonly object Receiver;
            internal readonly object Date;
            internal readonly int SimReturn;
            internal readonly long Deadline;

            internal Resume(object proxy, object receiver, object date, int simReturn, long deadline)
            {
                Proxy = proxy;
                Receiver = receiver;
                Date = date;
                SimReturn = simReturn;
                Deadline = deadline;
            }
        }

        [DllImport(NativeModule, EntryPoint = "oh_task_restore_resume", ExactSpelling = true)]
        private static extern int ScheduleResume(ulong id, uint remainingTicks);

        internal static readonly bool Enabled =
            Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_TASKS") == "1";

        internal static readonly bool SimEnabled = Enabled
            && Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_SIM_TASKS") == "1";

        internal static int Continued
        {
            get { return Volatile.Read(ref continued); }
        }

        internal static int SimContinued
        {
            get { return Volatile.Read(ref simContinued); }
        }

        /// <summary>Commits a supported saved continuation after the original reference patch.</summary>
        public static bool TryRestore(object savedContext, ulong id)
        {
            if (!Enabled || savedContext == null || id == 0)
                return false;
            ulong loader = ManagedTaskBridge.CurrentTask();
            if ((loader == 0 && !ManagedTaskBridge.IsInitialRestore(id)) || loader == id)
                return false;

            object task = BootTrace.ReadField(savedContext, "mTaskContext");
            if (task == null)
                return false;
            object ticks = BootTrace.ReadField(task, "mSleepTicks");
            var frames = BootTrace.ReadField(task, "mFrames") as Array;
            if (!(ticks is int) || (int)ticks < 0 || frames == null || frames.Length != 3
                || BootTrace.ReadField(savedContext, "mNativeYieldingCall") != null
                || BootTrace.ReadField(task, "mYieldCallback") != null
                || !Equals(BootTrace.ReadField(task, "mNativeYieldCall"), 0u)
                || !Equals(BootTrace.ReadField(task, "mYieldedMethodHandle"), default(RuntimeMethodHandle)))
                return false;

            int simReturn = SimEnabled ? BootTrace.FindSimpleSimReturn(frames) : 0;
            bool isSim = simReturn == 1 || simReturn == 2;
            if (!isSim && !BootTrace.IsMinorPetStack(frames))
                return false;

            for (int index = 0; index < frames.Length; ++index)
            {
                object frame = frames.GetValue(index);
                if (BootTrace.ReadField(frame, "mFields") != null
                    || BootTrace.ReadField(frame, "mEvalStack") != null
                    || !Equals(BootTrace.ReadField(frame, "mSPOffset"), 0u)
                    || !Equals(BootTrace.ReadField(frame, "mVTSPOffset"), 0u)
                    || !Equals(BootTrace.ReadField(frame, "mRetValOffset"), index == 0 ? 0u : 8u)
                    || !Equals(BootTrace.ReadField(frame, "mArgsOffset"),
                        index == 1 || (isSim && index == 2) ? 8u : 0u))
                    return false;
            }

            object proxy = BootTrace.ReadField(frames.GetValue(0), "mThisObj");
            object receiver = BootTrace.ReadField(frames.GetValue(1), "mThisObj");
            object leafReceiver = BootTrace.ReadField(frames.GetValue(2), "mThisObj");
            if (proxy == null || receiver == null || proxy.GetType().FullName != "ScriptCore.ScriptProxy"
                || !ReferenceEquals(leafReceiver, isSim ? receiver : null)
                || !ReferenceEquals(proxy.GetType().GetProperty("Target").GetValue(proxy, null), receiver)
                || !Equals(BootTrace.ReadField(proxy.GetType().GetProperty("ObjectId").GetValue(proxy, null),
                    "mValue"), id))
                return false;

            var data = BootTrace.ReadField(savedContext, "mFieldData") as object[][];
            if (data == null || data.Length != 3 || !HasTwoFields(data[0])
                || data[0][0] != null || data[0][1] != null)
                return false;

            object date = null;
            if (isSim)
            {
                if (receiver.GetType() != ReadFrameMethod(frames.GetValue(2)).DeclaringType
                    || !HasSimFieldData(data))
                    return false;
            }
            else
            {
                date = ReadMinorPetDate(frames.GetValue(1), data);
                if (date == null)
                    return false;
            }

            lock (pending)
            {
                if (pending.ContainsKey(id))
                    return false;
                long deadline = checked(ManagedTaskBridge.Now() + (int)ticks);
                pending.Add(id, new Resume(proxy, receiver, date, isSim ? simReturn : 0, deadline));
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
                if (!pending.TryGetValue(id, out resume) || resume.SimReturn != 0
                    || !ReferenceEquals(resume.Receiver, pet))
                    return null;
                pending.Remove(id);
                if (ManagedTaskBridge.Now() == resume.Deadline)
                    Interlocked.Increment(ref continued);
                return resume.Date;
            }
        }

        /// <summary>Checks whether the current Sim should enter its original interaction call.</summary>
        public static bool HasSimResume(object actor)
        {
            ulong id = ManagedTaskBridge.CurrentTask();
            lock (pending)
            {
                Resume resume;
                return pending.TryGetValue(id, out resume) && resume.SimReturn != 0
                    && ReferenceEquals(resume.Receiver, actor);
            }
        }

        /// <summary>Consumes the return boundary for the restored Sim interaction.</summary>
        public static int TakeSimResume(object actor)
        {
            ulong id = ManagedTaskBridge.CurrentTask();
            lock (pending)
            {
                Resume resume;
                if (!pending.TryGetValue(id, out resume) || resume.SimReturn == 0
                    || !ReferenceEquals(resume.Receiver, actor))
                    return 0;
                pending.Remove(id);
                if (ManagedTaskBridge.Now() == resume.Deadline)
                    Interlocked.Increment(ref simContinued);
                return resume.SimReturn;
            }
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

        private static bool HasTwoFields(object[] fields)
        {
            return fields != null && fields.Length == 2;
        }

        private static object ReadMinorPetDate(object frame, object[][] data)
        {
            if (!HasTwoFields(data[1]) || !HasTwoFields(data[2])
                || !(data[2][0] is float) || !(data[2][1] is uint))
                return null;
            object date = data[1][0];
            object state = data[1][1];
            var locals = ReadFrameMethod(frame).GetMethodBody().LocalVariables;
            return date != null && state != null && locals.Count >= 2
                && date.GetType() == locals[0].LocalType && state.GetType() == locals[1].LocalType ? date : null;
        }

        private static bool HasSimFieldData(object[][] data)
        {
            // Both verified returns leave the evaluation stack empty and read none of these locals.
            object[] leaf = data[2];
            return (data[1] == null || data[1].Length == 0) && leaf != null && leaf.Length == 8
                && leaf[0] == null && leaf[1] == null && leaf[2] == null && leaf[3] is ulong
                && leaf[4] is float && leaf[5] is float && leaf[6] == null && leaf[7] is int;
        }

        private static System.Reflection.MethodBase ReadFrameMethod(object frame)
        {
            return System.Reflection.MethodBase.GetMethodFromHandle(
                (RuntimeMethodHandle)BootTrace.ReadField(frame, "mMethodHandle"));
        }
    }
}
