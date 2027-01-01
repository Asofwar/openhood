using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

namespace Sims3.SimIFace
{
    public struct TaskId
    {
        public readonly ulong Value;
        public TaskId(ulong value) { Value = value; }
    }

    public sealed class ResetException : Exception { }

    public interface ITask : IDisposable
    {
        TaskId ObjectId { get; set; }
        int ExecuteType { get; }
        void Simulate();
        void Stop();
    }
}

namespace Sims3.Gameplay.Utilities
{
    public sealed class SimClockUtils
    {
        private static SimClockUtils sSingleton = new SimClockUtils();
        public static bool Ready { get { return sSingleton != null; } }
    }
}

// Tests the public imports against a native bridge with generated stubs.
internal static class LegacyTaskTests
{
    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_AddObjectImpl", ExactSpelling = true)]
    private static extern void Add([MarshalAs(UnmanagedType.IUnknown)] object task, ulong id);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_DestroyObjectImpl", ExactSpelling = true)]
    private static extern void Remove(ulong id);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_GetTaskImpl", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
    private static extern Sims3.SimIFace.ITask Find(ulong id, bool preInit);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_DisableScriptImpl", ExactSpelling = true)]
    private static extern void Disable(ulong id);

    private sealed class Actor : Sims3.SimIFace.ITask
    {
        public Sims3.SimIFace.TaskId ObjectId { get; set; }
        public int ExecuteType { get; set; }
        public Action Step;
        public int Calls;
        public int Stops;
        public int Disposals;

        public void Simulate()
        {
            Require(ManagedTaskBridge.CurrentTask() == ObjectId.Value, "wrong owner on resume");
            ++Calls;
            Step();
        }

        public void Stop()
        {
            Require(Disposals == 0, "stopped after disposal");
            ++Stops;
        }
        public Action OnDispose;
        public void Dispose()
        {
            ++Disposals;
            if (OnDispose != null)
                OnDispose();
        }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }

    private static class Calendar
    {
        private static long sSimTickCnt = -1;
        public static long CurrentTicks { get { return sSimTickCnt + 17000; } }
    }

    private static class Simulator
    {
        private static long sSimTickCnt = -1;
        public static long TickCount { get { return sSimTickCnt; } }
    }

    private static void CheckTickPublication()
    {
        long entered = -1;
        long resumed = -1;
        ManagedTaskBridge.StartManaged(() =>
        {
            entered = Simulator.TickCount;
            ManagedTaskBridge.Sleep(3);
            resumed = Simulator.TickCount;
        });
        ManagedTaskBridge.AdvanceTo(6);
        Require(entered == 6 && resumed == -1, "simulator tick not visible to the worker on entry");
        ManagedTaskBridge.AdvanceTo(8);
        Require(Simulator.TickCount == 8 && Calendar.CurrentTicks == 17008 && resumed == -1,
            "idle time did not advance both clocks");
        ManagedTaskBridge.AdvanceTo(12);
        Require(resumed == 9 && resumed - entered == 3, "elapsed ticks at the worker wake");
        Require(Simulator.TickCount == 12 && Calendar.CurrentTicks == 17012,
            "calendar offset leaked into simulator time");
        const long late = (1L << 33) + 9;
        ManagedTaskBridge.AdvanceTo(late);
        Require(Simulator.TickCount == late && Calendar.CurrentTicks == late + 17000,
            "clock publication truncated the scheduler tick");
    }

    // An object whose script ends stays with its execution mode, so the
    // script starts again: a threaded one on the next tick.
    private static void CheckRestarts()
    {
        long tick = ManagedTaskBridge.Now();
        long entered = -1;
        var ended = new Actor { ExecuteType = 3, Step = () => entered = ManagedTaskBridge.Now() };
        Add(ended, 0);
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(ended.Calls == 1 && entered == tick, "an ended script waits for the next tick");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(ended.Calls == 2 && entered == tick, "an ended threaded script starts again");
        tick += 3;
        ManagedTaskBridge.AdvanceTo(tick);
        Require(ended.Calls == 5 && entered == tick, "one start on every tick of a long pass");
        ManagedTaskBridge.Wake(ended.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(ended.Calls == 5, "an early wake does not bring the next start forward");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(ended.Calls == 6 && entered == tick, "the start after an early wake");

        long woke = -1;
        var sleeper = new Actor { ExecuteType = 3 };
        sleeper.Step = () =>
        {
            entered = ManagedTaskBridge.Now();
            ManagedTaskBridge.Sleep(3);
            woke = ManagedTaskBridge.Now();
        };
        Add(sleeper, 0);
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(tick + 2);
        Require(sleeper.Calls == 1 && woke == -1, "a sleeping stack is not started again");
        ManagedTaskBridge.AdvanceTo(tick + 3);
        Require(sleeper.Calls == 1 && woke == tick + 3, "a sleeping stack ends first");
        ManagedTaskBridge.AdvanceTo(tick + 4);
        Require(sleeper.Calls == 2 && entered == tick + 4, "the start after a sleeping stack ended");

        int calls = ended.Calls;
        Remove(ended.ObjectId.Value);
        Remove(sleeper.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(tick + 9);
        Require(ended.Calls == calls && ended.Disposals == 1 && ended.Stops == 0,
            "an object removed between two starts");
        Require(sleeper.Calls == 2 && sleeper.Disposals == 1, "an object removed in its sleep");

        var leaving = new Actor { ExecuteType = 3 };
        leaving.Step = () => Remove(leaving.ObjectId.Value);
        Add(leaving, 0);
        ManagedTaskBridge.AdvanceTo(tick + 12);
        Require(leaving.Calls == 1 && leaving.Disposals == 1, "an object that removes itself and ends");

        // The script delays a call by returning until its time has come.
        long due = tick + 15;
        int fired = 0;
        var delayed = new Actor { ExecuteType = 3 };
        delayed.Step = () =>
        {
            if (ManagedTaskBridge.Now() < due)
                return;
            ++fired;
            Remove(delayed.ObjectId.Value);
        };
        Add(delayed, 0);
        ManagedTaskBridge.AdvanceTo(due - 1);
        Require(delayed.Calls == 3 && fired == 0, "a polling script starts on every tick");
        ManagedTaskBridge.AdvanceTo(due + 2);
        Require(delayed.Calls == 4 && fired == 1 && delayed.Disposals == 1, "its delayed call happens once");

        // Polls would hide the scripts that were lost, so they have their own total.
        Require((string)Internal("ScriptRestarts", "TakeSummary") == "SCRIPT_RESTART total 1; LegacyTaskTests+Actor returned 1",
            "a script that had run for a while");
        Require((string)Internal("ScriptRestarts", "TakePolls") == "SCRIPT_POLL total 12; LegacyTaskTests+Actor 12",
            "scripts that returned at once");
        Require(Internal("ScriptRestarts", "TakeSummary") == null && Internal("ScriptRestarts", "TakePolls") == null,
            "totals are shown once");
    }

    private static object Internal(string type, string method, params object[] arguments)
    {
        return typeof(ManagedTaskBridge).Assembly.GetType("OpenHood.Compat." + type, true)
            .GetMethod(method, BindingFlags.Static | BindingFlags.NonPublic).Invoke(null, arguments);
    }

    private delegate uint PortalHandler(ulong lot, ulong router, ulong owner, short from, short to, bool locked);

    private static void BrokenCamera(uint kind)
    {
        throw new FormatException("camera " + kind);
    }

    private const int ScriptFault = -2;

    // Script functions that native code calls. The caller learns that the
    // callback ran, and the report has the error with the callback's name.
    private static void CheckCallbackFailures()
    {
        const ulong owner = 0xFEDCBA9876543210UL;
        Action<ulong> broken = id => { throw new FormatException("handler"); };
        Action<int> look = kind => { throw new FormatException("look"); };
        IntPtr pointer = Marshal.GetIUnknownForObject(broken);
        IntPtr lookPointer = Marshal.GetIUnknownForObject(look);
        Require((int)Internal("AnimationPlaybackBridge", "Register", pointer) == 1
            && (int)Internal("AnimationPlaybackBridge", "Deliver", owner) == ScriptFault, "animation finished");
        Require((int)Internal("AnimationPlaybackBridge", "RegisterLook", 9u, lookPointer) == 1
            && (int)Internal("AnimationPlaybackBridge", "DeliverLook", 9u, 3) == ScriptFault, "look-at event");
        var token = (IntPtr)Internal("CasModelBridge", "Retain", pointer);
        Require((int)Internal("CasModelBridge", "Finish", token, owner, 1) == ScriptFault, "model swap");
        Internal("AnimationPlaybackBridge", "Register", IntPtr.Zero);
        Marshal.Release(pointer);
        Marshal.Release(lookPointer);
        PortalHandler portal = (a, b, c, d, e, f) => { throw new FormatException("portal"); };
        RouteLockBridge.TryRegisterRouteCallback(59, portal);
        Internal("RouteLockBridge", "QueryPortalLocked", 1UL, 2UL, owner, (ushort)0, (ushort)1, (byte)0, 0u);
        RouteLockBridge.TryRegisterRouteCallback(59, null);
        IntPtr type = Marshal.StringToHGlobalUni(typeof(LegacyTaskTests).FullName);
        IntPtr method = Marshal.StringToHGlobalUni("BrokenCamera");
        Internal("WorldEventBridge", "Register", 2u, 2u, type, method);
        Internal("CameraFollowBridge", "DeliverMap", 2u, 1u);
        Marshal.FreeHGlobal(type);
        Marshal.FreeHGlobal(method);
        Action<ulong, IntPtr, int, bool> list = (task, handle, kind, reset) => { throw new FormatException("list"); };
        IntPtr listPointer = Marshal.GetIUnknownForObject(list);
        Require((int)Internal("SacsEventBridge", "DispatchClip", listPointer, owner, IntPtr.Zero) == ScriptFault, "clip list");
        Marshal.Release(listPointer);
        // Never reached the script: native code records the unsupported call,
        // and it is no error of a script.
        Action wrong = () => { };
        IntPtr wrongPointer = Marshal.GetIUnknownForObject(wrong);
        Require((int)Internal("AnimationPlaybackBridge", "Register", wrongPointer) == 1
            && (int)Internal("AnimationPlaybackBridge", "Deliver", 0xBADUL) == 0, "a wrong signature is not delivered");
        Internal("AnimationPlaybackBridge", "Register", IntPtr.Zero);
        Marshal.Release(wrongPointer);
        // The end of a task is no error of the callback it happens in.
        Internal("ManagedTaskBridge", "CallbackFailed", "reset", owner,
            new TargetInvocationException(new Sims3.SimIFace.ResetException()));
        Internal("ManagedTaskBridge", "CheckFailures");
        string total = (string)Internal("ScriptFailures", "TakeSummary");
        foreach (string callback in new[] { "animation finished", "look-at event 3", "model swap",
            "portal lock", "camera event 2", "clip list" })
            Require(total.Contains("; callback " + callback + " System.FormatException 1"),
                callback + " is missing in " + total);
        Require(!total.Contains("reset"), "a reset is no failure: " + total);
        Require(!total.Contains("animation finished System.Reflection"), "an undelivered callback is no script failure: " + total);
        CheckEventYield();
    }

    private delegate void QueueHandler(uint type, uint subtype, uint id, string message);

    // GameObject.FadeIn(yield: true) in the handler of a clip event that no
    // task waits for. The check stands in the game's own Simulator class.
    private static void CheckEventYield()
    {
        const uint queue = 0x22fffff0;
        string cause = "Attempting to yield in a non-yielding context - ";
        QueueHandler handler = (type, subtype, id, message) => { throw new Exception(cause); };
        IntPtr pointer = Marshal.GetIUnknownForObject(handler);
        TextWriter console = Console.Out;
        var log = new StringWriter();
        Console.SetOut(log);
        try
        {
            Require((int)Internal("SacsEventBridge", "RegisterQueue", queue, pointer) == 1, "queue");
            for (int i = 0; i < 5; ++i)
                Require((int)Internal("SacsEventBridge", "Dispatch", queue, 80u, 6u, 102u, IntPtr.Zero, 0) == ScriptFault,
                    "the handler ran");
        }
        finally { Console.SetOut(console); }
        string[] lines = log.ToString().Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
        Require(lines.Length == 3 && lines[0].Contains("SCRIPT_EVENT_YIELD event 80/6 id 102 in LegacyTaskTests"),
            "a named line at counts 1, 2 and 4: " + log);
        Require(Internal("ScriptFailures", "TakeSummary") == null, "the yield is no script failure");
        Require(((string)Internal("ScriptFailures", "TakeYields")).StartsWith("SCRIPT_EVENT_YIELD total 5; "), "its total");
        // Nothing else is excused, neither another error nor another callback.
        cause = "Attempting to walk";
        Internal("SacsEventBridge", "Dispatch", queue, 80u, 6u, 102u, IntPtr.Zero, 0);
        Internal("SacsEventBridge", "RegisterQueue", queue, IntPtr.Zero);
        Marshal.Release(pointer);
        Action<ulong> finished = id => { throw new Exception("Attempting to yield in a non-yielding context - "); };
        pointer = Marshal.GetIUnknownForObject(finished);
        Internal("AnimationPlaybackBridge", "Register", pointer);
        Internal("AnimationPlaybackBridge", "Deliver", 5UL);
        Internal("AnimationPlaybackBridge", "Register", IntPtr.Zero);
        Marshal.Release(pointer);
        string total = (string)Internal("ScriptFailures", "TakeSummary");
        Require(total.Contains("callback SACS event 80 System.Exception 1")
            && total.Contains("callback animation finished System.Exception 1"), "other failures count: " + total);
    }

    // Finalizers run on the thread of the pass, after its last task.
    private static void CheckFinalizers()
    {
        var late = new Actor { ExecuteType = 4 };
        var order = new List<string>();
        late.Step = () =>
        {
            order.Add("task");
            Remove(late.ObjectId.Value);
        };
        Add(late, 0);
        int home = System.Threading.Thread.CurrentThread.ManagedThreadId;
        FinalizerGate.Defer(() => order.Add(
            System.Threading.Thread.CurrentThread.ManagedThreadId == home ? "finalizer" : "other thread"));
        ManagedTaskBridge.AdvanceTo(ManagedTaskBridge.Now());
        Require(string.Join(" ", order.ToArray()) == "task finalizer", "finalizers after the pass: "
            + string.Join(" ", order.ToArray()));
    }

    private static void CheckScriptFailures()
    {
        long tick = ManagedTaskBridge.Now();
        // An error while the save loads stays in the log, but does not fail
        // the measured session that begins later.
        Internal("ManagedTaskBridge", "CallbackFailed", "loading", 7UL, new FormatException("early"));
        Require(((string)Internal("ScriptFailures", "Report")).Contains("callback loading"), "a boot test sees it");
        TextWriter output = Console.Out;
        var early = new StringWriter();
        Console.SetOut(early);
        try { Internal("ManagedTaskBridge", "KeepPlaying", true); }
        finally { Console.SetOut(output); }
        Require(early.ToString().Contains("While loading, not counted for the session: SCRIPT_TASK_FAILED total 1; callback loading"),
            "loading errors are named apart: " + early);
        Require((string)Internal("ScriptFailures", "Report") == "", "no script has failed yet");
        var threaded = new Actor { ExecuteType = 3 };
        threaded.Step = () =>
        {
            if (threaded.Calls < 3)
                throw new ArgumentException("bad\nrequest " + threaded.Calls);
        };
        Add(threaded, 0);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(threaded.Calls == 1, "a failed script waits for its next turn");
        ManagedTaskBridge.AdvanceTo(tick + 1);
        ManagedTaskBridge.AdvanceTo(tick + 2);
        Require(threaded.Calls == 3, "a failed threaded script starts again");

        var poll = new Actor { ExecuteType = 4 };
        poll.Step = () =>
        {
            if (poll.Calls == 1)
                throw new FormatException("poll");
        };
        Add(poll, 0);
        ManagedTaskBridge.AdvanceTo(tick + 3);
        ManagedTaskBridge.AdvanceTo(tick + 3);
        Require(poll.Calls >= 2, "a failed poll starts again");

        var single = new Actor { ExecuteType = 2, Step = () => { throw new FormatException("once"); } };
        Add(single, 0);
        ManagedTaskBridge.AdvanceTo(tick + 5);
        Require(single.Calls == 1, "a single call does not start again");

        var report = ((string)Internal("ScriptFailures", "Report")).Split('\n');
        Require(report.Length == 2 && report[0].Contains("LegacyTaskTests+Actor")
            && report[0].Contains("System.ArgumentException: bad | request 1") && report[0].Contains(" at "),
            "the first failure leads the report: " + report[0]);
        Require(report[1] == "SCRIPT_TASK_FAILED total 4; LegacyTaskTests+Actor System.ArgumentException 2"
            + "; LegacyTaskTests+Actor System.FormatException 2", "count and list: " + report[1]);
        Require((string)Internal("ScriptFailures", "TakeSummary") == report[1]
            && Internal("ScriptFailures", "TakeSummary") == null, "a total is shown once");

        // The log stays small: a line for each new pair, then for powers of two.
        TextWriter console = Console.Out;
        var log = new StringWriter();
        Console.SetOut(log);
        try
        {
            for (int i = 0; i < 1000; ++i)
                Internal("ScriptFailures", "Record", new object(), 7UL, 1L, new FormatException("often"));
        }
        finally { Console.SetOut(console); }
        string[] lines = log.ToString().Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
        Require(lines.Length == 10 && lines[9].EndsWith("number 512"), "bounded log: " + lines.Length);
        Require(((string)Internal("ScriptFailures", "TakeSummary")).Contains("FormatException 1000"),
            "the total counts every failure");
        log = new StringWriter();
        Console.SetOut(log);
        try
        {
            foreach (Type type in typeof(object).Assembly.GetTypes())
            {
                if (!typeof(Exception).IsAssignableFrom(type) || type.IsAbstract
                    || type.GetConstructor(new[] { typeof(string) }) == null)
                    continue;
                Internal("ScriptFailures", "Record", new object(), 7UL, 1L,
                    Activator.CreateInstance(type, "cause of " + type.Name));
            }
        }
        finally { Console.SetOut(console); }
        lines = log.ToString().Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
        // A few constructors take a parameter name or ignore the text.
        int named = Array.FindAll(lines, line => line.Contains(" first ") && line.Contains("cause of ")).Length;
        Require(named > 50, "pairs past the first twenty name their cause: " + named + " of " + lines.Length);
        Internal("ScriptFailures", "TakeSummary");

        CheckCallbackFailures();

        // Like the original, an error in the clean-up is noted and the object is gone.
        var broken = new Actor { ExecuteType = 3, Step = () => { } };
        broken.OnDispose = () => { throw new FormatException("dispose"); };
        Add(broken, 0);
        ManagedTaskBridge.AdvanceTo(tick + 5);
        Remove(broken.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(tick + 5);
        Require(broken.Disposals == 1 && ((string)Internal("ScriptFailures", "TakeSummary")).Contains(
            "FormatException 3"), "an error in Dispose does not end the session");

        // The bridge itself failing is no script error, even inside a script.
        Remove(threaded.ObjectId.Value);
        Remove(poll.ObjectId.Value);
        Add(new Actor { ExecuteType = 3,
            Step = () => ManagedTaskBridge.Start(ManagedTaskBridge.CurrentTask(), () => { }) }, 0);
        bool stopped = false;
        try { ManagedTaskBridge.AdvanceTo(tick + 6); }
        catch (InvalidOperationException error)
        {
            stopped = error.Message.Contains("Native task operation failed: register");
        }
        Require(stopped, "a failure of the bridge ends the session");

        // Without memory the next start would only fail again.
        typeof(ManagedTaskBridge).GetField("firstFailure", BindingFlags.Static | BindingFlags.NonPublic)
            .SetValue(null, null);
        Add(new Actor { ExecuteType = 3, Step = () => { throw new OutOfMemoryException(); } }, 0);
        stopped = false;
        try { ManagedTaskBridge.AdvanceTo(tick + 7); }
        catch (InvalidOperationException error)
        {
            stopped = error.Message.Contains("System.OutOfMemoryException");
        }
        Require(stopped, "a lack of memory ends the session");
    }

    public static int Main()
    {
        var bind = typeof(ManagedTaskBridge).GetMethod("EnableSimClock",
            BindingFlags.Static | BindingFlags.NonPublic);
        bind.Invoke(null, new object[] { typeof(Calendar), typeof(Simulator) });
        ManagedTaskBridge.EnableLegacyRegistration();
        // A non-simulating interaction target must still have a retrievable proxy.
        const ulong fixedId = 0x123400000007UL;
        var target = new Actor { ExecuteType = 1, ObjectId = new Sims3.SimIFace.TaskId(fixedId) };
        Add(target, fixedId);
        Require(ReferenceEquals(Find(fixedId, false), target), "missing pending interaction target");
        Require(ReferenceEquals(Find(fixedId, true), target), "missing pre-init interaction target");
        var duplicate = new Actor { ExecuteType = 1 };
        Add(duplicate, fixedId);
        Require(duplicate.ObjectId.Value == 0 && ReferenceEquals(Find(fixedId, false), target),
            "duplicate registration replaced a live target");
        var passive = new Actor { ExecuteType = 1 };
        Add(passive, 0);
        Require(passive.ObjectId.Value != 0 && ReferenceEquals(Find(passive.ObjectId.Value, false), passive),
            "allocated passive task missing");
        ManagedTaskBridge.AdvanceTo(0);
        Require(target.Calls == 0 && passive.Calls == 0, "non-simulating task was dispatched");
        Require(ReferenceEquals(Find(fixedId, false), target), "interaction target lost after publication");
        Remove(fixedId);
        Remove(fixedId);
        Require(ReferenceEquals(Find(fixedId, false), target), "removed before processing pending removals");
        Disable(passive.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(Find(fixedId, false) == null && Find(fixedId, true) == null
            && Find(passive.ObjectId.Value, false) == null, "retired task still visible");
        Require(target.Disposals == 1 && target.Stops == 0 && passive.Disposals == 1,
            "non-simulating task cleanup");

        var timer = new Actor { ExecuteType = 4 };
        float elapsed = 0;
        bool released = false;
        timer.Step = () =>
        {
            if (elapsed >= 0.5f)
            {
                released = true;
                Remove(timer.ObjectId.Value);
            }
        };
        Add(timer, 0);
        Require(timer.ObjectId.Value != 0, "unassigned task");
        Require(ReferenceEquals(Find(timer.ObjectId.Value, false), timer), "timer missing after add");
        ManagedTaskBridge.AdvanceTo(0);
        Require(timer.Calls == 1 && !released, "failed first poll");
        elapsed = 0.25f;
        ManagedTaskBridge.AdvanceTo(0);
        Require(timer.Calls == 2 && !released, "no second poll at the same game tick");
        elapsed = 0.5f;
        ManagedTaskBridge.AdvanceTo(0);
        Require(timer.Calls == 3 && released, "timer did not release");
        Require(timer.Disposals == 0, "self-removal disposed on the active stack");
        ManagedTaskBridge.AdvanceTo(0);
        Require(timer.Calls == 3 && ManagedTaskBridge.Now() == 0, "destroyed task ran again");
        Require(timer.Stops == 0 && timer.Disposals == 1, "self-removal cleanup");
        Require(Find(timer.ObjectId.Value, false) == null, "retired timer still visible");

        var once = new Actor { ExecuteType = 2, Step = () => { } };
        Add(once, 0);
        ManagedTaskBridge.AdvanceTo(0);
        ManagedTaskBridge.AdvanceTo(0);
        Require(once.Calls == 1, "one-shot task repeated");
        Require(ReferenceEquals(Find(once.ObjectId.Value, false), once), "finished one-shot lost");
        Remove(once.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(once.Calls == 1 && once.Disposals == 1 && once.Stops == 0,
            "one-shot registration must survive until explicit removal");

        // Disabling an independent timer terminates its script even when the
        // UI does not immediately follow it with a call to DestroyObject.
        var disabled = new Actor { ExecuteType = 4, Step = () => { } };
        Add(disabled, 0);
        ManagedTaskBridge.AdvanceTo(0);
        Disable(0);
        Disable(disabled.ObjectId.Value);
        Disable(disabled.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(disabled.Calls == 1 && disabled.Disposals == 1, "disabled timer ran again");
        var notification = new Actor { ExecuteType = 4, Step = () => { } };
        Add(notification, 0);
        Disable(notification.ObjectId.Value);
        Remove(notification.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(notification.Calls == 0 && notification.Disposals == 1, "disable then destroy cleanup");

        const ulong id = 0x100000001UL;
        var retired = new Actor { ExecuteType = 4, Step = () => { } };
        Add(retired, id);
        Require(retired.ObjectId.Value == id, "explicit task ID was not assigned");
        ManagedTaskBridge.AdvanceTo(0);
        Remove(retired.ObjectId.Value);
        Remove(retired.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(retired.Calls == 1 && retired.Stops == 0 && retired.Disposals == 1, "external removal");

        var pending = new Actor { ExecuteType = 4, Step = () => { } };
        Add(pending, 0);
        Remove(pending.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(0);
        Require(pending.Calls == 0 && pending.Stops == 0 && pending.Disposals == 1, "removed before dispatch");

        var sleeping = new Actor { ExecuteType = 4, Step = () =>
        {
            ManagedTaskBridge.Sleep(5);
            throw new InvalidOperationException("cancelled stack resumed");
        }};
        ManagedTaskBridge.StartManaged(() => Add(sleeping, 0));
        ManagedTaskBridge.AdvanceTo(0);
        Require(sleeping.ObjectId.Value != 0 && sleeping.Calls == 0, "child ran in the registration pass");
        ManagedTaskBridge.AdvanceTo(0);
        Remove(sleeping.ObjectId.Value);
        ManagedTaskBridge.AdvanceTo(5);
        Require(sleeping.Calls == 1 && sleeping.Stops == 1 && sleeping.Disposals == 1, "sleeping stack cleanup");
        var threaded = new Actor { ExecuteType = 3, Step = () =>
        {
            ManagedTaskBridge.Sleep(1);
            throw new InvalidOperationException("removed task reached its deadline in the same pass");
        }};
        Add(threaded, 0);
        Require(ReferenceEquals(Find(threaded.ObjectId.Value, false), threaded), "missing threaded task");
        ManagedTaskBridge.StartManaged(() => Remove(threaded.ObjectId.Value));
        ManagedTaskBridge.AdvanceTo(6);
        Require(threaded.Calls == 1 && threaded.Disposals == 1, "remove before a due wake in the same pass");
        Require(timer.Disposals == 1 && retired.Disposals == 1, "a task was disposed twice");
        CheckTickPublication();
        CheckRestarts();
        CheckFinalizers();
        CheckScriptFailures();
        Console.WriteLine("Managed task passes, removal and clock publication passed.");
        return 0;
    }
}
