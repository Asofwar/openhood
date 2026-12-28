using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using ScriptCore;

namespace Sims3.SimIFace
{
    public sealed class ResetException : Exception { }

    public interface ITask : IDisposable
    {
        ScriptCore.ScriptProxy.GuidValue ObjectId { get; set; }
        int ExecuteType { get; }
        void Simulate();
        void Stop();
    }

    public static class Simulator
    {
        public static Action<uint> Wait;
        public static void Sleep(uint ticks)
        {
            if (Wait == null)
                throw new InvalidOperationException("Repeated the saved sleep.");
            // CheckYieldingContext of the game.
            if (ManagedTaskBridge.CurrentTask() == 0)
                throw new Exception("Attempting to yield in a non-yielding context - ");
            Wait(ticks);
        }
    }
}

namespace ScriptCore
{
    public struct TaskField
    {
        public int mIndex;
        public RuntimeTypeHandle mTypeHandle;
    }

    public struct TaskFrame
    {
        public RuntimeMethodHandle mMethodHandle;
        public uint mMethodChecksum, mIPOffset, mSPOffset;
        public ScriptProxy mThisObj;
        public TaskField[] mFields;
        public object[] mEvalStack;
    }

    public struct TaskContext
    {
        public RuntimeMethodHandle mYieldedMethodHandle;
        public TaskFrame[] mFrames;
        public int mSleepTicks;
        public Delegate mYieldCallback;
        public uint mNativeYieldCall;
    }

    public sealed class ScriptProxy : Sims3.SimIFace.ITask
    {
        public sealed class GuidValue
        {
            public ulong mValue;
            public GuidValue(ulong value) { mValue = value; }
        }
        public GuidValue ObjectId { get; set; }
        public int ExecuteType { get; set; }
        public object mSavedTaskContext;
        public int Entries, Resumes;
        public long Tick;
        public ulong Worker;
        public Action AfterResume;
        public Action OnReset;
        public Action OnDispose;
        public int Failures, Resets, Leaves, Disposals, LeavesAtDispose;
        public ulong ResetTask;

        public void Stop() { throw new InvalidOperationException("Unexpected stop after a reset."); }
        public void Dispose()
        {
            LeavesAtDispose = Leaves;
            ++Disposals;
            if (OnDispose != null)
                OnDispose();
        }

        public void Simulate()
        {
            ++Entries;
            try
            {
                Sims3.SimIFace.Simulator.Sleep(10);
                ++Resumes;
                Tick = ManagedTaskBridge.Now();
                Worker = ManagedTaskBridge.CurrentTask();
                if (AfterResume != null)
                    AfterResume();
            }
            catch (Sims3.SimIFace.ResetException)
            {
                ++Resets;
                ResetTask = ManagedTaskBridge.CurrentTask();
                if (OnReset != null)
                    OnReset();
            }
            catch (Exception)
            {
                // The original resets the object and passes the error on.
                ++Failures;
                throw;
            }
            finally { ++Leaves; }
        }
    }
}

// Run with the Rust scheduler mapped as OpenHoodTaskBridge.dll.
public static class SavedTaskResumeTests
{
    private const BindingFlags Statics = BindingFlags.Static | BindingFlags.NonPublic;
    private const BindingFlags Instance = BindingFlags.Instance | BindingFlags.NonPublic;
    private static readonly Dictionary<ulong, object> proxies = new Dictionary<ulong, object>();
    private static readonly MethodInfo simulate = typeof(ScriptProxy).GetMethod("Simulate");
    private static uint afterSleep;
    private static object scope;

    [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_task_park", ExactSpelling = true)]
    private static extern sbyte Park();

    [DllImport("OpenHoodTaskBridge", EntryPoint = "ScriptProxy_SetResetState", ExactSpelling = true)]
    private static extern void SetResetState(ulong id, int status);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_task_cancel", ExactSpelling = true)]
    private static extern int Cancel(ulong id);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_AddObjectImpl", ExactSpelling = true)]
    private static extern void Add([MarshalAs(UnmanagedType.IUnknown)] object task, ulong id);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "Simulator_DestroyObjectImpl", ExactSpelling = true)]
    private static extern void Destroy(ulong id);

    private sealed class Context
    {
        public TaskContext mTaskContext;
        public object[][] mFieldData = { new object[0] };
        public object mNativeYieldingCall = null;
    }

    public static void Main()
    {
        Require(AssemblyRewriter.EnableSavedTaskContinuations(), "continuations enabled");
        string image = typeof(SavedTaskResumeTests).Assembly.Location;
        Require(AssemblyRewriter.RegisterLayoutImage(File.ReadAllBytes(image)), "synthetic assembly registered");
        using (var module = ModuleDefinition.ReadModule(image))
        {
            var method = (MethodDefinition)module.LookupToken(simulate.MetadataToken);
            var site = method.Body.Instructions.Single(i => i.Operand is MethodReference
                && ((MethodReference)i.Operand).Name == "Sleep");
            int word;
            Require(MintLayout.Build(method).TryGetReturn(site, out word), "saved sleep location");
            afterSleep = (uint)word;
        }
        var scopeType = typeof(BootTrace).GetNestedType("SavedProxyScope", BindingFlags.NonPublic);
        scope = Activator.CreateInstance(scopeType, Instance, null, new object[] { proxies, null }, null);
        ManagedTaskBridge.EnableLegacyRegistration();
        VerifySavedTimersAndWakes();
        VerifyPartialPass();
        VerifyLateRejection();
        VerifyRunningRestore();
        VerifyImportedSleep();
        VerifyDestruction(44, false);
        VerifyDestruction(45, true);
        VerifyCreatedDestruction();
        VerifyPendingCreationCancellation();
        VerifyReleaseWithoutRemoval();
        VerifyLostReservation();
        VerifyRestarts();
        VerifyAbandonedCalls();
        VerifyProxyModes();
        VerifyScriptlessDisposal();
        VerifyResets();
        VerifyFailingResetHandlers();
        VerifyResetInsideCallback();
        VerifyFailingRemovalHandlers();
        VerifyLostPermit();
        VerifyResetFailure();
    }

    // The stack of a save ends once, then the object's own Simulate follows.
    private static void VerifyRestarts()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = ManagedTaskBridge.Sleep;
        current.SetValue(null, scope);
        var saved = Restore(81, 2, false, "RestoreObjectStack", 3);
        ManagedTaskBridge.AdvanceTo(tick + 2);
        Verify(saved, tick + 2);
        ManagedTaskBridge.AdvanceTo(tick + 2);
        Require(saved.Entries == 0, "not in the tick in which the saved stack ended");
        ManagedTaskBridge.AdvanceTo(tick + 3);
        Require(saved.Entries == 1 && saved.Resumes == 1, "the script starts again after its saved stack");
        ManagedTaskBridge.AdvanceTo(tick + 13);
        Require(saved.Entries == 1 && saved.Resumes == 2, "the new stack runs alone");

        // A reset inside the script is a normal end for the bridge.
        saved.AfterResume = () => { throw new Sims3.SimIFace.ResetException(); };
        ManagedTaskBridge.AdvanceTo(tick + 24);
        Require(saved.Entries == 2 && saved.Resets == 1, "the script was reset");
        ManagedTaskBridge.AdvanceTo(tick + 25);
        Require(saved.Entries == 3, "a reset script starts again");

        // The catch of the saved frame sees an error, then a new stack starts.
        var keepPlaying = typeof(ManagedTaskBridge).GetMethod("KeepPlaying", Statics);
        keepPlaying.Invoke(null, new object[] { true });
        var failing = Restore(82, 2, false, "RestoreObjectStack", 3);
        failing.AfterResume = () => { throw new ArgumentException("saved"); };
        ManagedTaskBridge.AdvanceTo(tick + 27);
        Require(failing.Entries == 0 && failing.Failures == 1 && failing.Leaves == 1,
            "an error passes the catch of the saved frame");
        ManagedTaskBridge.AdvanceTo(tick + 28);
        Require(failing.Entries == 1 && failing.Resumes == 1, "the script starts again after an error");
        keepPlaying.Invoke(null, new object[] { false });
        Require((int)remove.Invoke(null, new object[] { 82UL }) == 1, "the failed object is removed");

        // Destroyed while it waits for its next start: nothing is left to interrupt.
        ManagedTaskBridge.AdvanceTo(tick + 35);
        Require(saved.Resets == 2 && (int)remove.Invoke(null, new object[] { 81UL }) == 1,
            "the reset object is removed");
        ManagedTaskBridge.AdvanceTo(tick + 50);
        Require(saved.Entries == 3 && saved.Resets == 2 && saved.Disposals == 1,
            "a removed object does not start again");
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    // A failed script starts again on its thread. Calls that it left pending are not its callers.
    private static void VerifyAbandonedCalls()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var keepPlaying = typeof(ManagedTaskBridge).GetMethod("KeepPlaying", Statics);
        var pending = typeof(TaskFrameCapture).GetMethod("Snapshot", Statics);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = ManagedTaskBridge.Sleep;
        current.SetValue(null, scope);
        keepPlaying.Invoke(null, new object[] { true });
        var failing = Restore(1083, 2, false, "RestoreObjectStack", 3);
        ManagedTaskBridge.AdvanceTo(tick + 2);
        ManagedTaskBridge.AdvanceTo(tick + 3);
        failing.AfterResume = () =>
        {
            TaskFrameCapture.Enter(0, default(RuntimeMethodHandle), default(RuntimeTypeHandle), null, new object[0],
                null, TaskFrameCapture.Depth());
            throw new ArgumentException("abandoned");
        };
        ManagedTaskBridge.AdvanceTo(tick + 13);
        ManagedTaskBridge.AdvanceTo(tick + 14);
        Require(failing.Failures == 1 && failing.Entries == 2, "the failed script started again");
        object left = "not asked";
        failing.AfterResume = () => { left = pending.Invoke(null, new object[] { true }); };
        ManagedTaskBridge.AdvanceTo(tick + 24);
        Require(left == null, "an abandoned call stays below the new start");
        keepPlaying.Invoke(null, new object[] { false });
        Require((int)remove.Invoke(null, new object[] { 1083UL }) == 1, "the restarted object is removed");
        ManagedTaskBridge.AdvanceTo(tick + 40);
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    private static void VerifySavedTimersAndWakes()
    {
        var ready = Restore(31, -1);
        var timed = Restore(32, 4, false, "RestoreViaTaskControl");
        TaskContext context;
        Require(OriginalScriptImports.GetTaskContext(32, true, out context)
            && context.mSleepTicks == 4 && context.mFrames.Length == 1
            && context.mFrames[0].mThisObj == timed
            && context.mFrames[0].mMethodHandle.Equals(simulate.MethodHandle)
            && context.mFrames[0].mFields == null, "methods-only context crosses the original export");
        uint checksum;
        Require(OriginalScriptImports.GetMethodChecksum(simulate, out checksum)
            && OriginalScriptImports.GetTaskContext(32, false, out context)
            && context.mFrames[0].mIPOffset == afterSleep
            && context.mFrames[0].mMethodChecksum == checksum,
            "the original handle and the full frame identify the same method body");
        Require(!OriginalScriptImports.SetTaskContext(32, ref context),
            "a sleeping worker cannot accept a second pending stack");
        var early = Restore(33, 9);
        var parked = Restore(34, -2);
        Require(ManagedTaskBridge.AdvanceTo(2) == 1, "only the ready stack ran");
        Verify(ready, 0);
        Require(ManagedTaskBridge.Wake(33), "a saved timer can be woken early");
        Require(ManagedTaskBridge.AdvanceTo(10) == 2, "a wake replaces the timer");
        Verify(early, 2);
        Verify(timed, 4);
        Require(parked.Resumes == 0 && ManagedTaskBridge.Wake(34), "an indefinite sleep requires a wake");
        Require(ManagedTaskBridge.AdvanceTo(11) == 1, "one parked continuation ran");
        Verify(parked, 10);
        Require(Count("Accepted") == 4 && Count("Continued") == 4, "count every entry, including the early wake");
    }

    private static void VerifyPartialPass()
    {
        var first = Restore(41, 0);
        var second = Restore(42, 0);
        var advance = typeof(ManagedTaskBridge).GetMethod("AdvanceAtMost", Statics);
        Require((int)advance.Invoke(null, new object[] { 11L, 1, 10000 }) == 1 && second.Resumes == 0,
            "a partial load pass may leave ready saved tasks at the current tick");
        Verify(first, 11);
        Require(ManagedTaskBridge.AdvanceTo(11) == 1, "the live pass drains the remaining worker");
        Verify(second, 11);
    }

    private static void VerifyLateRejection()
    {
        var rejected = Restore(35, 2, true);
        Require(Count("Rejected") == 1 && rejected.Resumes == 0, "an invalid word cannot continue");
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        Require(!workers.Contains(35UL), "a rejected stack leaves registration to PendingAdds");
        int starts = 0;
        ManagedTaskBridge.Start(35, () => ++starts);
        Require(ManagedTaskBridge.AdvanceTo(14) == 1 && starts == 1, "the original GUID can be registered once");
    }

    private static void VerifyRunningRestore()
    {
        var waiting = NewProxy(36, 2, true);
        bool reset = false;
        ManagedTaskBridge.Start(36, () =>
        {
            Require(Park() == 1, "the worker obtained a second permit");
            reset = !SavedTaskResume.RunCommitted(waiting);
        });
        ManagedTaskBridge.Start(37, () =>
        {
            Require(!RestoreObjectStack(36), "reject a broken running stack");
            Require(ManagedTaskBridge.Wake(36), "the original loader owns the wake on failure");
        });
        Require(ManagedTaskBridge.AdvanceTo(15) == 3 && reset, "a rejected running worker takes the original reset");

        var valid = NewProxy(39, 2, false);
        ManagedTaskBridge.Start(39, () =>
        {
            Require(Park() == 1 && SavedTaskResume.RunCommitted(valid), "the waiting worker resumes in place");
        });
        ManagedTaskBridge.Start(40, () => Require(RestoreObjectStack(39), "the loader commits the running stack"));
        Require(ManagedTaskBridge.AdvanceTo(18) == 3, "a running worker receives only its saved timer");
        Verify(valid, 17);
    }

    private static void VerifyProxyModes()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = ManagedTaskBridge.Sleep;
        current.SetValue(null, scope);

        // A Task proxy starts again on the next pass, also at the same tick.
        var task = Restore(83, 1, false, "RestoreObjectStack", 4);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(task.Resumes == 1 && task.Entries == 0, "the saved stack of a Task proxy");
        ManagedTaskBridge.AdvanceTo(tick);
        Require(task.Entries == 1, "a Task proxy starts again on the next pass");
        Require((int)remove.Invoke(null, new object[] { 83UL }) == 1, "remove the Task proxy");

        var created = new ScriptProxy { ObjectId = new ScriptProxy.GuidValue(84), ExecuteType = 3 };
        proxies.Add(84, created);
        var start = typeof(ManagedTaskBridge).GetMethod("StartSaved", Statics);
        workers.Add(84UL, start.Invoke(null, new object[] { 84UL, created }));
        ManagedTaskBridge.AdvanceTo(tick);
        Require(created.Entries == 1, "a proxy without a saved stack starts");
        ManagedTaskBridge.AdvanceTo(tick += 10);
        Require(created.Resumes == 1 && created.Entries == 1, "its script ends");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(created.Entries == 2, "and starts again");
        Require((int)remove.Invoke(null, new object[] { 84UL }) == 1, "remove that proxy");
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    // Most objects have no script to run. The original disposes them too, and
    // a car's Dispose takes the task that drives it.
    private static void VerifyScriptlessDisposal()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        Action<ulong> destroy = id => Require((int)remove.Invoke(null, new object[] { id }) == 1, "remove " + id);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = ManagedTaskBridge.Sleep;
        current.SetValue(null, scope);
        var car = new ScriptProxy { ObjectId = new ScriptProxy.GuidValue(85), ExecuteType = 1 };
        proxies.Add(85, car);
        var driver = Restore(86, 1, false, "RestoreObjectStack", 3);
        car.OnDispose = () => destroy(86);
        int disposedInTask = -1;
        driver.AfterResume = () =>
        {
            destroy(85);
            disposedInTask = car.Disposals;
        };
        ManagedTaskBridge.AdvanceTo(tick + 3);
        Require(disposedInTask == 0 && car.Disposals == 1, "a scriptless object is disposed after the current permit");
        Require(driver.Resumes == 1 && driver.Entries == 0 && driver.Disposals == 1,
            "its task is gone before the next start");
        Require((int)remove.Invoke(null, new object[] { 85UL }) == 0 && car.Disposals == 1, "disposed once");
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    private static void VerifyResets()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = SleepAdapter();
        current.SetValue(null, scope);

        // Between two passes nobody runs. The reset comes first in the next one.
        var sleeper = Restore(90, 2, false, "RestoreObjectStack", 3);
        ManagedTaskBridge.AdvanceTo(tick += 3);
        Require(sleeper.Resumes == 1 && sleeper.Entries == 1, "the sleeper has a stack of its own");
        var thread = (System.Threading.Thread)workers[90UL];
        SetResetState(90, 1);
        Require(sleeper.Resets == 0, "a request alone runs nothing");
        ManagedTaskBridge.AdvanceTo(tick);
        Require(sleeper.Resets == 1 && sleeper.ResetTask == 0 && sleeper.Resumes == 1 && sleeper.Leaves == 2,
            "a sleeping script is reset outside its task");
        Require(sleeper.Entries == 2 && ReferenceEquals(thread, workers[90UL]) && thread.IsAlive,
            "the script starts again in the same tick");
        ManagedTaskBridge.AdvanceTo(tick += 10);
        Require(sleeper.Resets == 1 && sleeper.Resumes == 2 && sleeper.Worker == 90, "the new stack runs normally");

        // Another script asks. The sleeper takes its turn in the same pass.
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(sleeper.Entries == 3, "asleep again");
        ManagedTaskBridge.Start(91, () => { SetResetState(90, 1); SetResetState(90, 1); });
        ManagedTaskBridge.AdvanceTo(tick);
        Require(sleeper.Resets == 2 && sleeper.ResetTask == 90 && sleeper.Entries == 3, "a reset on its own turn");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(sleeper.Resets == 2 && sleeper.Entries == 4, "one reset, then a new start on the next tick");

        // A withdrawn request, and one for an object that has no stack now.
        ManagedTaskBridge.Start(92, () => { SetResetState(90, 1); SetResetState(90, 0); });
        ManagedTaskBridge.AdvanceTo(tick);
        Require(sleeper.Resets == 2 && sleeper.Resumes == 3, "a withdrawn request only wakes the sleeper");
        SetResetState(90, 1);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(sleeper.Resets == 2 && sleeper.Entries == 5, "nothing to reset between two starts");

        // A script resets itself. It goes on to its next sleep.
        bool continued = false;
        sleeper.AfterResume = () =>
        {
            sleeper.AfterResume = null;
            SetResetState(90, 1);
            continued = true;
            Sims3.SimIFace.Simulator.Sleep(100);
            continued = false;
        };
        ManagedTaskBridge.AdvanceTo(tick += 10);
        Require(continued && sleeper.Resets == 2, "a script runs on after its own request");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(continued && sleeper.Resets == 3 && sleeper.ResetTask == 0 && sleeper.Entries == 6,
            "its next sleep is interrupted");

        // A second request while the handler runs belongs to a stack that ends.
        sleeper.OnReset = () => { sleeper.OnReset = null; SetResetState(90, 1); };
        SetResetState(90, 1);
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(sleeper.Resets == 4 && sleeper.Entries == 7, "a request from the handler ends with its stack");

        // Outside its task the handler cannot wait. The rest of the stack is dropped.
        Failures("StartSession");
        bool woke = false;
        sleeper.OnReset = () => { sleeper.OnReset = null; Sims3.SimIFace.Simulator.Sleep(1); woke = true; };
        SetResetState(90, 1);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(!woke && sleeper.Resets == 5 && sleeper.Entries == 8, "a wait in the handler drops the stack");
        Require(Failures("TakeSummary") == null, "a refused wait in the reset pass is no script failure");
        Require(Failures("TakeResetYields").StartsWith("SCRIPT_RESET_YIELD total 1; ScriptCore.ScriptProxy in SavedTaskResumeTests"),
            "it has a line of its own");

        // On its own turn it can, and a second reset then breaks that wait.
        sleeper.OnReset = () => { sleeper.OnReset = null; Sims3.SimIFace.Simulator.Sleep(4); woke = true; };
        ManagedTaskBridge.Start(93, () => SetResetState(90, 1));
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(tick += 4);
        Require(woke && sleeper.Resets == 6 && sleeper.Entries == 8, "the handler may wait on its own turn");
        ManagedTaskBridge.AdvanceTo(++tick);
        woke = false;
        sleeper.OnReset = () => { sleeper.OnReset = null; Sims3.SimIFace.Simulator.Sleep(4); woke = true; };
        ManagedTaskBridge.Start(94, () => SetResetState(90, 1));
        ManagedTaskBridge.AdvanceTo(tick);
        SetResetState(90, 1);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(!woke && sleeper.Resets == 7 && sleeper.Entries == 10, "a reset of a waiting handler ends the stack");

        // The handler destroys its own object.
        sleeper.OnReset = () => remove.Invoke(null, new object[] { 90UL });
        SetResetState(90, 1);
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(sleeper.Resets == 8 && sleeper.Entries == 10 && sleeper.Disposals == 1 && !thread.IsAlive,
            "an object destroyed by its handler does not start again");

        // Destroyed with a request pending: one reset for both.
        var doomed = Restore(95, 2, false, "RestoreObjectStack", 3);
        ManagedTaskBridge.AdvanceTo(tick += 3);
        SetResetState(95, 1);
        Require((int)remove.Invoke(null, new object[] { 95UL }) == 1, "the flagged object is destroyed");
        ManagedTaskBridge.AdvanceTo(tick += 20);
        Require(doomed.Resets == 1 && doomed.Disposals == 1 && doomed.Entries == 1, "one reset and no new start");

        // A saved stack that has not run yet is reset at its saved sleep.
        var parked = Restore(96, 50, false, "RestoreObjectStack", 3);
        SetResetState(96, 1);
        int continued96 = Continued();
        ManagedTaskBridge.AdvanceTo(tick);
        Require(Continued() == continued96 + 1, "a reset enters the saved stack at its sleep");
        Require(parked.Resets == 1 && parked.Resumes == 0 && parked.Entries == 1, "a parked saved stack is reset");
        Require((int)remove.Invoke(null, new object[] { 96UL }) == 1, "remove it");

        // PostLoad asks for its own object. The restored stack inherits the request.
        typeof(ManagedTaskBridge).GetMethod("RunInitialization", Statics).Invoke(null,
            new object[] { 97UL, (Action)(() => SetResetState(97, 1)) });
        var loaded = Restore(97, 50, false, "RestoreObjectStack", 3);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(loaded.Resets == 1 && loaded.Resumes == 0 && loaded.Entries == 1, "a request from PostLoad is served");
        Require((int)remove.Invoke(null, new object[] { 97UL }) == 1, "remove it too");
        ManagedTaskBridge.AdvanceTo(++tick);

        var tally = typeof(ManagedTaskBridge).Assembly.GetType("OpenHood.Compat.ScriptResets", true)
            .GetMethod("TakeSummary", Statics);
        var totals = (string)tally.Invoke(null, null);
        // The ten handlers above and the one that a second reset broke off.
        Require(totals.StartsWith("SCRIPT_RESET total 11; ") && totals.Contains(
            "; ScriptCore.ScriptProxy in the reset pass by SavedTaskResumeTests.VerifyResets 6; "),
            "resets by class, place and caller: " + totals);
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    // The managed facade drops the I1 result. Exercise that exact boundary
    // with a synthetic adapter and the native export from the generated bindings.
    private static Action<uint> SleepAdapter()
    {
        using (var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition("ScriptCore",
            new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = assembly.MainModule;
            var owner = new TypeDefinition("ScriptCore", "Simulator", Mono.Cecil.TypeAttributes.Public,
                module.TypeSystem.Object);
            module.Types.Add(owner);
            owner.Fields.Add(new FieldDefinition("Facade", Mono.Cecil.FieldAttributes.Private,
                module.ImportReference(typeof(Sims3.SimIFace.Simulator))));
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var import = new MethodDefinition("Simulator_SleepImpl", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, module.TypeSystem.Boolean);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, import.Name, native);
            import.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            import.MethodReturnType.MarshalInfo = new MarshalInfo(NativeType.I1);
            import.MethodReturnType.HasFieldMarshal = true;
            owner.Methods.Add(import);
            var sleep = new MethodDefinition("Sleep", Mono.Cecil.MethodAttributes.Public, module.TypeSystem.Void);
            sleep.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            owner.Methods.Add(sleep);
            var il = sleep.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Call, import);
            il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);
            assembly.Write(image);
            PInvokeRedirect.Configure(System.Text.Encoding.UTF8.GetBytes("ScriptCore\t"
                + import.MetadataToken.ToInt32() + "\t" + import.Name));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "sleep import consumed");
            using (var redirected = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            using (var test = new MemoryStream())
            {
                redirected.MainModule.ModuleReferences.Single().Name = Path.Combine(
                    AppDomain.CurrentDomain.BaseDirectory, "OpenHoodTaskBridge.dll");
                redirected.Write(test);
                var type = Assembly.Load(test.ToArray()).GetType("ScriptCore.Simulator", true);
                return (Action<uint>)Delegate.CreateDelegate(typeof(Action<uint>),
                    System.Runtime.Serialization.FormatterServices.GetUninitializedObject(type), type.GetMethod("Sleep"));
            }
        }
    }

    private static void VerifyImportedSleep()
    {
        var sleep = SleepAdapter();
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        current.SetValue(null, scope);
        try
        {
            foreach (ulong id in new ulong[] { 61, 62 })
            {
                var task = Restore(id, -1);
                bool returned = false;
                Action destroy = () => Require((int)remove.Invoke(null, new object[] { id }) == 1,
                    "one successful removal");
                task.AfterResume = () =>
                {
                    if (id == 61)
                        destroy();
                    sleep(id == 61 ? uint.MaxValue : 5U);
                    returned = true;
                };
                if (id == 62)
                    ManagedTaskBridge.Start(63, destroy);
                ManagedTaskBridge.AdvanceTo(18);
                Require(!returned && task.Resets == 1 && task.ResetTask == 0 && task.Leaves == 1,
                    "removal must interrupt the suspended call once, with no current task");
                Require(task.Disposals == 1 && task.LeavesAtDispose == 1, "dispose follows the interrupted call");
            }
            bool woke = false;
            ManagedTaskBridge.Start(64, () => { sleep(1); woke = true; });
            ManagedTaskBridge.AdvanceTo(18);
            Require(!woke, "ordinary sleep yields its permit");
            Require(ManagedTaskBridge.Wake(64) && ManagedTaskBridge.AdvanceTo(18) == 1 && woke,
                "ordinary wake returns from the adapter");
            VerifyPostLoadWait(sleep);
            VerifyPostLoadYieldCheck();
            VerifyThreadedChildRemoval(sleep, remove);
        }
        finally { current.SetValue(null, null); }
    }

    // An object that waits in PostLoad loses the rest of the call and its script.
    private static void VerifyPostLoadWait(Action<uint> sleep)
    {
        var run = typeof(ManagedTaskBridge).GetMethod("RunInitialization", Statics);
        ulong during = 0;
        Require((bool)run.Invoke(null, new object[] { 165UL, (Action)(() => during = ManagedTaskBridge.CurrentTask()) })
            && during == 165, "a PostLoad without a wait completes");
        foreach (bool swallow in new[] { false, true })
        {
            bool entered = false, returned = false;
            Action load = () =>
            {
                entered = true;
                try { sleep(0); }
                catch (Exception) { if (!swallow) throw; }
                if (swallow)
                    throw new InvalidOperationException("from the dropped remainder");
                returned = true;
            };
            Require(!(bool)run.Invoke(null, new object[] { 166UL, load }) && entered && !returned,
                "a PostLoad ends at its first wait");
            typeof(ManagedTaskBridge).GetMethod("CheckFailures", Statics).Invoke(null, null);
        }

        var proxies = (IDictionary)scope.GetType().GetField("Proxies", Instance).GetValue(scope);
        var lookup = typeof(BootTrace).GetMethod("FindBoundSavedProxy", Statics);
        var proxy = new ScriptProxy { ExecuteType = 3 };
        proxies.Add(166UL, proxy);
        Require(ReferenceEquals(lookup.Invoke(null, new object[] { scope, 166UL }), proxy), "bound before PostLoad");
        typeof(BootTrace).GetMethod("DropWaitingProxy", Statics).Invoke(null, new object[] { scope, 166UL });
        Require(lookup.Invoke(null, new object[] { scope, 166UL }) == null && proxy.Disposals == 0,
            "the proxy is dropped without its Dispose");
    }

    // The scripts ask the game whether they may wait. In a PostLoad the original
    // says no, so an outfit is set at once and the object keeps its script.
    private static void VerifyPostLoadYieldCheck()
    {
        FieldInfo disabled;
        var check = YieldCheck(out disabled);
        var run = typeof(ManagedTaskBridge).GetMethod("RunInitialization", Statics);
        Func<Action, bool> load = action => (bool)run.Invoke(null, new object[] { 167UL, action });
        Require(check(false) && check(true), "a script outside a PostLoad may wait");

        bool may = true;
        Require(load(() => may = check(false)) && !may, "a PostLoad that asks goes on without a wait");
        string refusal = null;
        Require(load(() =>
        {
            try { check(true); }
            catch (Exception error) { refusal = error.Message; }
        }) && refusal == "Attempting to yield in a non-yielding context!",
            "a refused wait is an ordinary exception of the script: " + refusal);
        Require(!load(() =>
        {
            try { check(true); }
            catch (Exception error) { throw new InvalidOperationException("observed", error); }
        }), "a refused wait that leaves the PostLoad drops the script");

        bool failed = false;
        try
        {
            load(() =>
            {
                try { check(true); }
                catch (Exception) { }
                throw new InvalidOperationException("another failure");
            });
        }
        catch (TargetInvocationException error)
        {
            failed = error.ToString().Contains("another failure");
        }
        Require(failed, "a caught refusal does not hide another failure");
        // The bridge keeps the first failure, and this one was asked for.
        typeof(ManagedTaskBridge).GetField("firstFailure", Statics).SetValue(null, null);

        disabled.SetValue(null, true);
        may = true;
        Require(load(() => may = check(true)) && !may, "the switch of the game answers first");
        disabled.SetValue(null, false);
        Require(check(false), "the refusal ends with the PostLoad");
    }

    // CheckYieldingContext of the interface assembly, which always allows the wait here.
    private static Func<bool, bool> YieldCheck(out FieldInfo disabled)
    {
        using (var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition("SimIFace",
            new Version(1, 0)), "SimIFace", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = assembly.MainModule;
            var owner = new TypeDefinition("Sims3.SimIFace", "Simulator", Mono.Cecil.TypeAttributes.Public,
                module.TypeSystem.Object);
            module.Types.Add(owner);
            var field = new FieldDefinition("Disabled", Mono.Cecil.FieldAttributes.Public
                | Mono.Cecil.FieldAttributes.Static, module.TypeSystem.Boolean);
            owner.Fields.Add(field);
            const Mono.Cecil.MethodAttributes shared = Mono.Cecil.MethodAttributes.Public
                | Mono.Cecil.MethodAttributes.Static;
            var getter = new MethodDefinition("get_YieldingDisabled", shared, module.TypeSystem.Boolean);
            owner.Methods.Add(getter);
            var il = getter.Body.GetILProcessor();
            il.Emit(OpCodes.Ldsfld, field);
            il.Emit(OpCodes.Ret);
            var check = new MethodDefinition("CheckYieldingContext", shared, module.TypeSystem.Boolean);
            check.Parameters.Add(new ParameterDefinition(module.TypeSystem.Boolean));
            owner.Methods.Add(check);
            il = check.Body.GetILProcessor();
            il.Emit(OpCodes.Call, getter);
            il.Emit(OpCodes.Ldc_I4_0);
            il.Emit(OpCodes.Ceq);
            il.Emit(OpCodes.Ret);
            assembly.Write(image);
            var type = Assembly.Load(AssemblyRewriter.Rewrite(image.ToArray())).GetType("Sims3.SimIFace.Simulator", true);
            disabled = type.GetField("Disabled");
            return (Func<bool, bool>)Delegate.CreateDelegate(typeof(Func<bool, bool>), type.GetMethod("CheckYieldingContext"));
        }
    }

    private static void VerifyThreadedChildRemoval(Action<uint> sleep, MethodInfo remove)
    {
        var update = new ScriptProxy { ExecuteType = 3 };
        Sims3.SimIFace.Simulator.Wait = ticks => sleep(0);
        try
        {
            Add(update, 0);
            var owner = Restore(68, -1);
            owner.AfterResume = () => remove.Invoke(null, new object[] { 68UL });
            owner.OnDispose = () =>
            {
                Require(update.Entries == 1 && update.Leaves == 0, "the update yielded in its first call");
                Destroy(update.ObjectId.mValue);
            };
            ManagedTaskBridge.AdvanceTo(18);
            ManagedTaskBridge.AdvanceTo(18);
            Require(owner.Disposals == 1 && update.Resumes == 0 && update.Resets == 1
                && update.LeavesAtDispose == 1 && update.Disposals == 1,
                "an owner's disposal must interrupt its threaded update before the next sleep return");
        }
        finally { Sims3.SimIFace.Simulator.Wait = null; }
    }

    private static void VerifyDestruction(ulong id, bool sleep)
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var lookup = typeof(BootTrace).GetMethod("FindBoundSavedProxy", Statics);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        var proxy = Restore(id, -1);
        var thread = (System.Threading.Thread)workers[id];
        var waiting = Restore(id + 10, -2);
        var nested = Restore(id + 30, -2);
        var parked = (System.Threading.Thread)workers[id + 10];
        bool continued = false, woke = false, exited = false;
        current.SetValue(null, scope);
        try
        {
            waiting.OnReset = () =>
            {
                Require((int)remove.Invoke(null, new object[] { id + 30 }) == 1 && nested.Resets == 0,
                    "a nested removal must wait for the current handler to return");
            };
            proxy.AfterResume = () =>
            {
                try
                {
                    Require((int)remove.Invoke(null, new object[] { id + 10 }) == 1
                        && workers.Contains(id + 10) && parked.IsAlive,
                        "the removed stack must not run inside the deleting task");
                    Require((int)remove.Invoke(null, new object[] { id }) == 1
                        && (int)remove.Invoke(null, new object[] { id }) == 0,
                        "a running proxy can remove itself exactly once");
                    Require(lookup.Invoke(null, new object[] { scope, id }) == null
                        && ReferenceEquals(workers[id], System.Threading.Thread.CurrentThread)
                        && ManagedTaskBridge.CurrentTask() == id,
                        "the proxy is hidden while its worker completes the current permit");
                    continued = true;
                    if (sleep)
                    {
                        ManagedTaskBridge.Sleep(1);
                        woke = true;
                    }
                }
                finally
                {
                    lock (workers)
                        exited = workers.Contains(id);
                }
            };
            Require(ManagedTaskBridge.AdvanceTo(18) == 1 && continued && exited && !woke,
                "the dispatcher drains the current permit, including a final yield");
            Require(!workers.Contains(id) && !thread.IsAlive && !workers.Contains(id + 10)
                && !parked.IsAlive && waiting.Resumes == 0 && waiting.Resets == 1
                && waiting.LeavesAtDispose == 1 && waiting.Disposals == 1 && proxy.Disposals == 1
                && nested.Resets == 1 && nested.LeavesAtDispose == 1 && nested.Resumes == 0,
                "all removed workers have left the scope before the next dispatch");
            int starts = 0;
            ManagedTaskBridge.Start(id, () => ++starts);
            Require((int)remove.Invoke(null, new object[] { id }) == 0,
                "a late repeated deletion cannot retire another worker");
            Require(ManagedTaskBridge.AdvanceTo(18) == 1 && starts == 1,
                "the scheduler releases the identifier after the worker exits");
        }
        finally { current.SetValue(null, null); }
    }

    private static void VerifyReleaseWithoutRemoval()
    {
        var abandoned = Restore(65, -2);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        typeof(ManagedTaskBridge).GetMethod("RetireParked", Statics).Invoke(null, new object[] { 65UL, workers[65UL] });
        Require(abandoned.Entries == 0 && abandoned.Resets == 0 && abandoned.Leaves == 0
            && abandoned.Resumes == 0 && abandoned.Disposals == 0, "world release must not reset a removed task");
        workers.Remove(65UL);
    }

    // Last: the bridge must keep this script failure visible to the host.
    private static string Failures(string method)
    {
        return (string)typeof(ManagedTaskBridge).Assembly.GetType("OpenHood.Compat.ScriptFailures", true)
            .GetMethod(method, Statics).Invoke(null, null);
    }

    private static int Continued()
    {
        return (int)typeof(SavedTaskResume).GetProperty("Continued", Statics).GetValue(null, null);
    }

    // Resets already run while a save loads, before a failing script may be
    // played over. The original only prints what leaves the handler.
    private static void VerifyFailingResetHandlers()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = SleepAdapter();
        current.SetValue(null, scope);
        Failures("StartSession");
        var parked = Restore(101, 50, false, "RestoreObjectStack", 3);
        parked.OnReset = () => { throw new ArgumentException("handler"); };
        SetResetState(101, 1);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(parked.Resets == 1 && parked.Entries == 1, "the loading goes on after a failing handler");
        // The same on its own turn.
        ManagedTaskBridge.Start(102, () => SetResetState(101, 1));
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(parked.Resets == 2 && parked.Entries == 2, "and on the turn of the object");
        Require(Failures("TakeSummary").StartsWith(
            "SCRIPT_TASK_FAILED total 2; ScriptCore.ScriptProxy System.ArgumentException 2"), "the log has both");

        // An error of the bridge stays fatal, wherever it surfaces.
        var broken = typeof(ManagedTaskBridge).GetNestedType("BridgeFailure", BindingFlags.NonPublic);
        parked.OnReset = () =>
        {
            throw (Exception)Activator.CreateInstance(broken, Instance, null, new object[] { "bridge" }, null);
        };
        SetResetState(101, 1);
        string message = null;
        // The worker reports its end shortly after the pass has let it go.
        for (int i = 0; i < 100 && message == null; ++i)
        {
            try { ManagedTaskBridge.AdvanceTo(tick); System.Threading.Thread.Sleep(10); }
            catch (InvalidOperationException error) { message = error.Message; }
        }
        Require(message != null && message.Contains("BridgeFailure: bridge"), "a bridge error ends the session: " + message);
        typeof(ManagedTaskBridge).GetField("firstFailure", Statics).SetValue(null, null);
        remove.Invoke(null, new object[] { 101UL });
        ManagedTaskBridge.AdvanceTo(++tick);
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    // An object of a save can be removed before its stack runs for the first
    // time. An error of its handler is no more fatal than after the first run.
    private static void VerifyFailingRemovalHandlers()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var keepPlaying = typeof(ManagedTaskBridge).GetMethod("KeepPlaying", Statics);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = SleepAdapter();
        current.SetValue(null, scope);
        keepPlaying.Invoke(null, new object[] { true });
        var waiting = Restore(105, 50, false, "RestoreObjectStack", 3);
        waiting.OnReset = () => Sims3.SimIFace.Simulator.Sleep(1);
        var failing = Restore(106, 50, false, "RestoreObjectStack", 3);
        failing.OnReset = () => { throw new ArgumentException("removal"); };
        int entered = Continued();
        foreach (ulong id in new ulong[] { 105, 106 })
            Require((int)remove.Invoke(null, new object[] { id }) == 1, "removed before its first run");
        ManagedTaskBridge.AdvanceTo(tick);
        ManagedTaskBridge.AdvanceTo(++tick);
        foreach (var proxy in new[] { waiting, failing })
            Require(proxy.Resets == 1 && proxy.ResetTask == 0 && proxy.Resumes == 0 && proxy.Entries == 0
                && proxy.LeavesAtDispose == 1 && proxy.Disposals == 1, "one reset, then the disposal");
        Require(Continued() == entered, "a removed stack is retired before entry");
        Require(Failures("TakeResetYields").StartsWith("SCRIPT_RESET_YIELD total 1; ScriptCore.ScriptProxy in "),
            "the refused wait has its own line");
        Require(Failures("TakeSummary") == "SCRIPT_TASK_FAILED total 1; ScriptCore.ScriptProxy System.ArgumentException 1",
            "the other error is counted once");
        keepPlaying.Invoke(null, new object[] { false });
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    private delegate void QueueHandler(uint type, uint subtype, uint id, string message);

    // A script enters a state, and native code sends it an event at once. Its
    // handler sleeps, and the reset arrives there. No exception can cross the
    // native frames, so the script itself is reset at its next sleep.
    private static void VerifyResetInsideCallback()
    {
        const uint queue = 0x22fffff1;
        var events = typeof(ManagedTaskBridge).Assembly.GetType("OpenHood.Compat.SacsEventBridge", true);
        var dispatch = events.GetMethod("Dispatch", Statics);
        var register = events.GetMethod("RegisterQueue", Statics);
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        long tick = ManagedTaskBridge.Now();
        Sims3.SimIFace.Simulator.Wait = SleepAdapter();
        current.SetValue(null, scope);
        bool handled = false, went = false, overslept = false;
        ulong returnedIn = 0;
        QueueHandler handler = (type, subtype, id, message) =>
        {
            Sims3.SimIFace.Simulator.Sleep(50);
            handled = true;
        };
        IntPtr pointer = Marshal.GetIUnknownForObject(handler);
        Require((int)register.Invoke(null, new object[] { queue, pointer }) == 1, "queue");
        var script = Restore(103, 1, false, "RestoreObjectStack", 3);
        script.AfterResume = () =>
        {
            script.AfterResume = null;
            dispatch.Invoke(null, new object[] { queue, 80u, 3u, 1u, IntPtr.Zero, 0 });
            went = true;
            returnedIn = ManagedTaskBridge.CurrentTask();
            Sims3.SimIFace.Simulator.Sleep(50);
            overslept = true;
        };
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(!went && !handled, "the handler sleeps inside the native call");
        SetResetState(103, 1);
        ManagedTaskBridge.AdvanceTo(tick);
        Require(!handled && went && returnedIn == 103, "the native call returns and the script keeps its turn");
        ManagedTaskBridge.AdvanceTo(++tick);
        Require(!overslept && script.Resets == 1 && script.Entries == 1, "the reset reaches the script itself");
        ManagedTaskBridge.AdvanceTo(tick += 10);
        Require(script.Resets == 1 && script.Resumes == 2, "it is reset once");
        Marshal.Release(pointer);
        GC.KeepAlive(handler);
        remove.Invoke(null, new object[] { 103UL });
        ManagedTaskBridge.AdvanceTo(++tick);
        current.SetValue(null, null);
        Sims3.SimIFace.Simulator.Wait = null;
    }

    private static void VerifyResetFailure()
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var pending = Restore(66, -2);
        pending.OnReset = () => { throw new Sims3.SimIFace.ResetException(); };
        current.SetValue(null, scope);
        try
        {
            ManagedTaskBridge.Start(67, () => remove.Invoke(null, new object[] { 66UL }));
            bool failed = false;
            try { ManagedTaskBridge.AdvanceTo(ManagedTaskBridge.Now() + 1); }
            catch (InvalidOperationException error)
            {
                failed = error.Message.Contains("Managed task 66 failed: Sims3.SimIFace.ResetException");
            }
            Require(failed && pending.Resets == 1 && pending.LeavesAtDispose == 1,
                "even a second reset exception from the handler is a real script error");
        }
        finally { current.SetValue(null, null); }
    }

    private static void VerifyPendingCreationCancellation()
    {
        var boot = typeof(BootTrace);
        var current = boot.GetField("postLoadProxyScope", Statics);
        var complete = boot.GetMethod("CompleteCreatedProxy", Statics);
        var remove = boot.GetMethod("RemoveSavedObjectProxy", Statics);
        var owner = Activator.CreateInstance(current.FieldType, Instance, null,
            new object[] { new Dictionary<ulong, object>(), null }, null);
        owner.GetType().GetField("Promoted", Instance).SetValue(owner, new Dictionary<ulong, object>());
        var workers = (IDictionary)owner.GetType().GetField("Workers", Instance).GetValue(owner);
        var rows = (IDictionary)owner.GetType().GetField("Created", Instance).GetValue(owner);
        current.SetValue(null, owner);
        try
        {
            for (int execution = 2; execution <= 4; ++execution)
            {
                ulong id = 0xf000000000000000UL + (ulong)execution;
                var proxy = new ScriptProxy();
                var entry = Activator.CreateInstance(boot.GetNestedType("CreatedProxy", BindingFlags.NonPublic),
                    Instance, null, new object[] { proxy }, null);
                rows.Add(id, entry);
                Require((bool)complete.Invoke(null, new object[] { owner, id, entry, execution }),
                    "live creation reserves a first permit");
                var worker = (System.Threading.Thread)workers[id];
                Require(worker != null && !ManagedTaskBridge.Wake(id) && proxy.Entries == 0,
                    "the pending worker cannot be woken before publication");
                Require((int)remove.Invoke(null, new object[] { id }) == 1
                    && !worker.IsAlive && !workers.Contains(id) && proxy.Entries == 0,
                    "cancelling a pending creation releases its parked worker");
            }
        }
        finally { current.SetValue(null, null); }
    }

    private static void VerifyCreatedDestruction()
    {
        const ulong id = 46;
        var boot = typeof(BootTrace);
        var current = boot.GetField("postLoadProxyScope", Statics);
        var remove = boot.GetMethod("RemoveSavedObjectProxy", Statics);
        var created = (IDictionary)scope.GetType().GetField("Created", Instance).GetValue(scope);
        var order = (List<ulong>)scope.GetType().GetField("CreatedOrder", Instance).GetValue(scope);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        var entry = boot.GetNestedType("CreatedProxy", BindingFlags.NonPublic);
        created.Add(id, Activator.CreateInstance(entry, Instance, null, new object[] { new ScriptProxy() }, null));
        order.Add(id);
        var start = typeof(ManagedTaskBridge).GetMethod("StartParked", Statics);
        Action action = () =>
        {
            Require((int)remove.Invoke(null, new object[] { id }) == 1
                && !created.Contains(id) && !order.Contains(id) && workers.Contains(id),
                "a created proxy can destroy itself before its worker exits");
        };
        var thread = (System.Threading.Thread)start.Invoke(null, new object[] { id, action });
        workers.Add(id, thread);
        current.SetValue(null, scope);
        try
        {
            Require(ManagedTaskBridge.AdvanceTo(18) == 1 && !thread.IsAlive && !workers.Contains(id),
                "the created worker retires after returning the permit");
            Require((int)remove.Invoke(null, new object[] { id }) == 0, "a created proxy is retired only once");
        }
        finally { current.SetValue(null, null); }
    }

    private static void VerifyLostPermit()
    {
        var lost = Restore(38, 1);
        Require(Cancel(38) == 1, "withdraw the native permit without retiring the saved stack");
        bool detected = false;
        try { ManagedTaskBridge.AdvanceTo(ManagedTaskBridge.Now() + 1); }
        catch (InvalidOperationException error) { detected = error.Message.Contains(38UL.ToString("X16")); }
        Require(detected && lost.Resumes == 0, "a missing continuation at the inclusive horizon identifies its GUID");
    }

    private static void VerifyLostReservation()
    {
        bool detected = false;
        try { Restore(43, 1, false, "InterruptRestore"); }
        catch (TargetInvocationException error)
        {
            detected = error.GetBaseException().Message.Contains(43UL.ToString("X16"));
        }
        Require(detected, "losing a valid timer reservation cannot fall back to starting from entry");
        ManagedTaskBridge.Start(43, () => { });
        Require(ManagedTaskBridge.AdvanceTo(18) == 1, "failed restoration releases the reserved GUID");
    }

    private static bool InterruptRestore(ulong id)
    {
        Require(ManagedTaskBridge.Wake(id), "replace the initial reservation before the timer is armed");
        return RestoreObjectStack(id);
    }

    private static ScriptProxy Restore(ulong id, int ticks, bool invalidWord = false, string callback = "RestoreObjectStack",
        int execution = 0)
    {
        var proxy = NewProxy(id, ticks, invalidWord);
        proxy.ExecuteType = execution;
        var restore = typeof(SavedTaskResumeTests).GetMethod(callback, Statics);
        typeof(BootTrace).GetMethod("RestoreInitialStack", Statics).Invoke(null,
            new object[] { scope, restore, id, proxy });
        Require(proxy.mSavedTaskContext == null, "the input context was consumed");
        return proxy;
    }

    private static ScriptProxy NewProxy(ulong id, int ticks, bool invalidWord)
    {
        var proxy = new ScriptProxy { ObjectId = new ScriptProxy.GuidValue(id) };
        var frame = new TaskFrame { mThisObj = proxy, mMethodHandle = simulate.MethodHandle,
            mIPOffset = invalidWord ? uint.MaxValue : afterSleep };
        proxy.mSavedTaskContext = new Context
        {
            mTaskContext = new TaskContext { mSleepTicks = ticks, mFrames = new[] { frame } }
        };
        proxies.Add(id, proxy);
        return proxy;
    }

    private static bool RestoreViaTaskControl(ulong id)
    {
        var proxy = (ScriptProxy)proxies[id];
        var source = (Context)proxy.mSavedTaskContext;
        TaskControlBridge.StageRestore(source);
        try
        {
            return OriginalScriptImports.SetTaskContext(id, ref source.mTaskContext);
        }
        finally
        {
            proxy.mSavedTaskContext = null;
        }
    }

    private static bool RestoreObjectStack(ulong id)
    {
        var proxy = (ScriptProxy)proxies[id];
        bool restored = SavedTaskResume.TryRestore(proxy.mSavedTaskContext, id);
        proxy.mSavedTaskContext = null;
        return restored;
    }

    private static int Count(string name)
    {
        return (int)typeof(SavedTaskResume).GetProperty(name, Statics).GetValue(null, null);
    }

    private static void Verify(ScriptProxy proxy, long tick)
    {
        Require(proxy.Entries == 0 && proxy.Resumes == 1 && proxy.Tick == tick && proxy.Worker == proxy.ObjectId.mValue,
            "each stack resumes once on its own worker at the expected tick");
    }

    private static void Require(bool condition, string rule)
    {
        if (!condition)
            throw new InvalidOperationException(rule);
    }
}
