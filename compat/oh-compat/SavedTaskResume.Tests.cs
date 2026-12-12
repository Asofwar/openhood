using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using Mono.Cecil;
using OpenHood.Compat;
using ScriptCore;

namespace Sims3.SimIFace
{
    public static class Simulator
    {
        public static void Sleep(uint ticks) { throw new InvalidOperationException("Repeated the saved sleep."); }
    }
}

namespace ScriptCore
{
    public sealed class ScriptProxy
    {
        public sealed class GuidValue { public ulong mValue; }
        public GuidValue ObjectId { get; set; }
        public object mSavedTaskContext;
        public int Entries, Resumes;
        public long Tick;
        public ulong Worker;
        public Action AfterResume;

        public void Simulate()
        {
            ++Entries;
            Sims3.SimIFace.Simulator.Sleep(10);
            ++Resumes;
            Tick = ManagedTaskBridge.Now();
            Worker = ManagedTaskBridge.CurrentTask();
            if (AfterResume != null)
                AfterResume();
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

    [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_task_cancel", ExactSpelling = true)]
    private static extern int Cancel(ulong id);

    private sealed class Context
    {
        public TaskContext mTaskContext;
        public object[][] mFieldData = { new object[0] };
        public object mNativeYieldingCall = null;
    }

    private sealed class TaskContext
    {
        public int mSleepTicks;
        public Frame[] mFrames;
        public object mYieldCallback = null;
        public uint mNativeYieldCall = 0;
        public RuntimeMethodHandle mYieldedMethodHandle = default(RuntimeMethodHandle);
    }

    private sealed class Frame
    {
        public ScriptProxy mThisObj;
        public RuntimeMethodHandle mMethodHandle = simulate.MethodHandle;
        public uint mIPOffset;
        public object mFields = null;
        public object[] mEvalStack = null;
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
        VerifySavedTimersAndWakes();
        VerifyPartialPass();
        VerifyLateRejection();
        VerifyRunningRestore();
        VerifyDestruction(44, false);
        VerifyDestruction(45, true);
        VerifyCreatedDestruction();
        VerifyPendingCreationCancellation();
        VerifyLostReservation();
        VerifyLostPermit();
    }

    private static void VerifySavedTimersAndWakes()
    {
        var ready = Restore(31, -1);
        var timed = Restore(32, 4);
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

    private static void VerifyDestruction(ulong id, bool sleep)
    {
        var current = typeof(BootTrace).GetField("postLoadProxyScope", Statics);
        var remove = typeof(BootTrace).GetMethod("RemoveSavedObjectProxy", Statics);
        var lookup = typeof(BootTrace).GetMethod("FindBoundSavedProxy", Statics);
        var workers = (IDictionary)scope.GetType().GetField("Workers", Instance).GetValue(scope);
        var proxy = Restore(id, -1);
        var thread = (System.Threading.Thread)workers[id];
        var waiting = Restore(id + 10, -2);
        var parked = (System.Threading.Thread)workers[id + 10];
        bool continued = false, woke = false, exited = false;
        current.SetValue(null, scope);
        try
        {
            proxy.AfterResume = () =>
            {
                try
                {
                    Require((int)remove.Invoke(null, new object[] { id + 10 }) == 1
                        && !workers.Contains(id + 10) && !parked.IsAlive,
                        "deleting a different parked task joins its worker immediately");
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
            Require(!workers.Contains(id) && !thread.IsAlive && waiting.Resumes == 0,
                "both saved workers have left the scope before the next dispatch");
            int starts = 0;
            ManagedTaskBridge.Start(id, () => ++starts);
            Require((int)remove.Invoke(null, new object[] { id }) == 0,
                "a late repeated deletion cannot retire another worker");
            Require(ManagedTaskBridge.AdvanceTo(18) == 1 && starts == 1,
                "the scheduler releases the identifier after the worker exits");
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
        try { ManagedTaskBridge.AdvanceTo(19); }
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

    private static ScriptProxy Restore(ulong id, int ticks, bool invalidWord = false, string callback = "RestoreObjectStack")
    {
        var proxy = NewProxy(id, ticks, invalidWord);
        var restore = typeof(SavedTaskResumeTests).GetMethod(callback, Statics);
        typeof(BootTrace).GetMethod("RestoreInitialStack", Statics).Invoke(null,
            new object[] { scope, restore, id, proxy });
        Require(proxy.mSavedTaskContext == null, "the input context was consumed");
        return proxy;
    }

    private static ScriptProxy NewProxy(ulong id, int ticks, bool invalidWord)
    {
        var proxy = new ScriptProxy { ObjectId = new ScriptProxy.GuidValue { mValue = id } };
        var frame = new Frame { mThisObj = proxy, mIPOffset = invalidWord ? uint.MaxValue : afterSleep };
        proxy.mSavedTaskContext = new Context
        {
            mTaskContext = new TaskContext { mSleepTicks = ticks, mFrames = new[] { frame } }
        };
        proxies.Add(id, proxy);
        return proxy;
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
