using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

namespace ScriptCore
{
    public struct TaskFieldReference { public int mFrameIndex, mFieldIndex; }
    public struct TaskFieldInfo { public int mIndex; public RuntimeTypeHandle mTypeHandle; }
    public struct TaskFrame
    {
        public RuntimeMethodHandle mMethodHandle;
        public uint mMethodChecksum, mIPOffset, mSPOffset;
        public object mThisObj;
        public TaskFieldInfo[] mFields;
        public object[] mEvalStack;
    }
    public struct TaskContext
    {
        public TaskFrame[] mFrames;
        public int mSleepTicks;
        public uint mNativeYieldCall;
    }

    public static class TaskControl
    {
        [DllImport("Sims3Common.dll")]
        public static extern bool TaskControl_GetTaskContext(ulong id, bool partial, out TaskContext context);

        [DllImport("Sims3Common.dll")]
        public static extern bool TaskControl_SetTaskContext(ulong id, ref TaskContext context);

        [DllImport("Sims3Common.dll")]
        public static extern bool TaskControl_GetMethodChecksum(IntPtr method, out uint checksum);

        public static bool GetTaskContext(ulong id, bool partial, out TaskContext context)
        {
            return TaskControl_GetTaskContext(id, partial, out context);
        }

        public static bool SetTaskContext(ulong id, ref TaskContext context)
        {
            return TaskControl_SetTaskContext(id, ref context);
        }

        public static bool GetMethodChecksum(RuntimeMethodHandle method, out uint checksum)
        {
            return TaskControl_GetMethodChecksum(method.Value, out checksum);
        }
    }
}

namespace Sims3.SimIFace
{
    public static class Simulator
    {
        public static Action<uint> OnSleep;
        public static void Sleep(uint ticks) { OnSleep(ticks); }
    }
}

public sealed class FrameWorker
{
    public int Result;
    public void Simulate()
    {
        int value = 13;
        Result = 100 + Inner(ref value);
        Result += value;
    }

    private static int Inner(ref int value)
    {
        Sims3.SimIFace.Simulator.Sleep(7);
        return ++value;
    }
}

public sealed class CatchingWorker
{
    private static void Step() { Sims3.SimIFace.Simulator.Sleep(10); }

    public void Simulate()
    {
        try { Step(); }
        catch (InvalidOperationException) { Sims3.SimIFace.Simulator.Sleep(11); }
    }
}

public enum Pace : byte { Slow, Fast }
public delegate bool LoopStep(Pace pace, short lap, string mark);

// The shape of a game action: a virtual entry, a loop in a generic base and a step behind a delegate.
public abstract class Act
{
    public string Log = "";
    public abstract bool Run();
    public bool Perform()
    {
        Log += "[";
        bool result = Run();
        Log += result ? "]" : "!";
        return result;
    }
}

public interface IRest { void Rest(int ticks); }
public sealed class Chair : IRest
{
    public void Rest(int ticks) { Sims3.SimIFace.Simulator.Sleep((uint)ticks); }
}

public abstract class LoopingAct<T> : Act where T : class, IRest
{
    public T Target;
    protected bool Relax()
    {
        for (int lap = 0; lap < 2; ++lap)
        {
            Target.Rest(20);
            Log += "r";
        }
        return true;
    }
    protected bool DoLoop(LoopStep step, short laps)
    {
        T kept = Target;
        bool result = true;
        for (short lap = 0; lap < laps; ++lap)
            result = step(Pace.Fast, lap, "s") && result;
        return result && ReferenceEquals(kept, Target);
    }
}

public sealed class PlainAct : Act
{
    public override bool Run()
    {
        for (int lap = 0; lap < 3; ++lap)
        {
            Sims3.SimIFace.Simulator.Sleep(20);
            Log += lap;
        }
        return true;
    }
}

public sealed class DelegateAct : LoopingAct<Chair>
{
    private bool Step(Pace pace, short lap, string mark)
    {
        Sims3.SimIFace.Simulator.Sleep(20);
        Log += mark + pace + lap;
        return true;
    }
    public override bool Run() { return DoLoop(Step, 3); }
}

public sealed class RestAct : LoopingAct<Chair>
{
    public RestAct() { Target = new Chair(); }
    public override bool Run() { return Relax(); }
}

public sealed class ListAct : LoopingAct<Chair>
{
    private bool Step(Pace pace, short lap, string mark) { Sims3.SimIFace.Simulator.Sleep(20); return true; }
    public override bool Run() { LoopStep step = Step; step += Step; return DoLoop(step, 1); }
}

public struct Walk
{
    public int Laps;
    public void Go() { Sims3.SimIFace.Simulator.Sleep(20); ++Laps; }
}

public sealed class StructAct : Act
{
    public override bool Run() { var walk = new Walk(); walk.Go(); return walk.Laps == 1; }
}

// A query by name. The capture does not follow it, although this one waits.
public abstract class Query { public abstract bool IsReady(); }
public sealed class WaitingQuery : Query
{
    public override bool IsReady() { return Rest(); }
    private static bool Rest() { Sims3.SimIFace.Simulator.Sleep(20); return true; }
}
public sealed class QueryAct : Act
{
    private readonly Query query = new WaitingQuery();
    public override bool Run() { return query.IsReady(); }
}

public sealed class ActWorker
{
    public Act Act;
    public void Simulate() { Act.Perform(); }
}

public static class TaskFrameCaptureTests
{
    private static readonly ICustomMarshaler opaque = OpaqueReferenceMarshaler.GetInstance(string.Empty);
    private static readonly MethodInfo invoke = typeof(TaskControlBridge).GetMethod("Invoke",
        BindingFlags.Static | BindingFlags.NonPublic);
    private static uint original;
    private static SavedTaskStack replay;

    private static IntPtr Call(string operation, IntPtr a, IntPtr b)
    {
        var kind = Enum.Parse(invoke.GetParameters()[0].ParameterType, operation);
        return (IntPtr)invoke.Invoke(null, new object[] { kind, 61UL, a, b, 5, 0u });
    }

    private static void Require(bool condition, string detail)
    {
        if (!condition)
            throw new InvalidOperationException(detail);
    }

    private static void Inspect(uint ticks)
    {
        Require(ticks == 7 && Call("Capture", IntPtr.Zero, IntPtr.Zero) != IntPtr.Zero, "worker capture");
        var context = opaque.MarshalManagedToNative(new ScriptCore.TaskContext());
        var slot = Marshal.AllocHGlobal(8);
        var value = opaque.MarshalManagedToNative(40);
        try
        {
            Require(Call("Methods", context, IntPtr.Zero) != IntPtr.Zero, "method list");
            var brief = (ScriptCore.TaskContext)opaque.MarshalNativeToManaged(context);
            Require(brief.mFrames.Length == 2 && brief.mFrames[0].mFields == null, "no field table for method list");
            Require(Call("Get", context, IntPtr.Zero) != IntPtr.Zero, "complete context");
            var state = (ScriptCore.TaskContext)opaque.MarshalNativeToManaged(context);
            Require(state.mSleepTicks == 5 && state.mFrames.Length == 2, "remaining ticks and frame count");
            Require(state.mFrames[0].mMethodChecksum == original && state.mFrames[0].mIPOffset != 0,
                "unmodified checksum and translated call site");
            Require(state.mFrames[0].mSPOffset == 2 && (int)state.mFrames[0].mEvalStack[1] == 100
                && ReferenceEquals(state.mFrames[0].mThisObj, state.mFrames[0].mEvalStack[0]),
                "saved operands below pending call arguments");
            Require(Type.GetTypeFromHandle(state.mFrames[1].mFields[0].mTypeHandle) == typeof(int).MakeByRefType(),
                "by-ref field type");
            const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
            var snapshot = typeof(TaskControlBridge).GetMethod("Inspect", statics).Invoke(null, new object[] { 61UL });
            var captured = (SavedTaskFrame[])snapshot.GetType().GetField("Frames",
                BindingFlags.NonPublic | BindingFlags.Instance).GetValue(snapshot);
            var frames = captured.Select(frame => new SavedTaskFrame(frame.Method, frame.Word, frame.This,
                (object[])frame.Values.Clone(), frame.Evaluation)).ToArray();
            var find = typeof(AssemblyRewriter).Assembly.GetType("OpenHood.Compat.SavedTaskLayout").GetMethod("Find", statics);
            string reason;
            replay = SavedTaskStack.Create(frames, candidate =>
                (MethodDefinition)find.Invoke(null, new object[] { candidate }), out reason);
            Require(replay != null, "resume captured frames: " + reason);
            var method = opaque.MarshalManagedToNative(state.mFrames[0].mMethodHandle);
            try
            {
                Require(Call("Checksum", method, slot) != IntPtr.Zero && (uint)Marshal.ReadInt32(slot) == original,
                    "checksum through an opaque method handle");
            }
            finally { opaque.CleanUpNativeData(method); }

            Marshal.WriteInt32(slot, 1);
            Marshal.WriteInt32(slot, 4, 0);
            var read = Call("GetValue", slot, IntPtr.Zero);
            Require((int)opaque.MarshalNativeToManaged(read) == 13, "by-ref dereference");
            Require(Call("SetValue", slot, value) == IntPtr.Zero, "cannot assign to the alias slot");
            Require(Call("Resolve", slot, IntPtr.Zero) != IntPtr.Zero
                && Marshal.ReadInt32(slot) == 0 && Marshal.ReadInt32(slot, 4) == 0, "alias source");
            Require(Call("SetValue", slot, value) != IntPtr.Zero, "write captured local");
            Marshal.WriteInt32(slot, 4, -1);
            Require(Call("GetValue", slot, IntPtr.Zero) == IntPtr.Zero, "bad index");
        }
        finally
        {
            Call("Resume", IntPtr.Zero, IntPtr.Zero);
            Marshal.FreeHGlobal(slot);
            opaque.CleanUpNativeData(value);
            opaque.CleanUpNativeData(context);
        }
    }

    private static string OnThread(Action action)
    {
        Exception error = null;
        var thread = new System.Threading.Thread(() =>
        {
            try { action(); }
            catch (Exception caught) { error = caught.InnerException ?? caught; }
        });
        thread.Start();
        thread.Join();
        return error == null ? null : error.Message;
    }

    // Runs an action that is saved and loaded at every wait, as if the player did so each time.
    private static string RunWithSaves(Assembly loaded, string name, int waits, string refusal)
    {
        const BindingFlags hidden = BindingFlags.Static | BindingFlags.Instance | BindingFlags.NonPublic;
        var worker = Activator.CreateInstance(loaded.GetType("ActWorker"));
        var act = Activator.CreateInstance(loaded.GetType(name));
        worker.GetType().GetField("Act").SetValue(worker, act);
        SavedTaskStack stack = null;
        Action<uint> save = ticks =>
        {
            Require(Call("Capture", IntPtr.Zero, IntPtr.Zero) != IntPtr.Zero, name + " capture");
            var context = opaque.MarshalManagedToNative(new ScriptCore.TaskContext());
            var error = Console.Error;
            var log = new StringWriter();
            try
            {
                Require(Call("Methods", context, IntPtr.Zero) != IntPtr.Zero, name + " method list");
                Console.SetError(log);
                bool kept = Call("Get", context, IntPtr.Zero) != IntPtr.Zero;
                Console.SetError(error);
                Require(kept == (refusal == null), name + " kept " + kept + ": " + log);
                Require(refusal == null || log.ToString().Contains(refusal), name + " refused as: " + log);
                if (!kept)
                    return;
                // The game's writer has only the handle of each frame.
                foreach (var frame in ((ScriptCore.TaskContext)opaque.MarshalNativeToManaged(context)).mFrames)
                {
                    var method = opaque.MarshalManagedToNative(frame.mMethodHandle);
                    var slot = Marshal.AllocHGlobal(4);
                    bool summed = Call("Checksum", method, slot) != IntPtr.Zero;
                    uint sum = unchecked((uint)Marshal.ReadInt32(slot));
                    Marshal.FreeHGlobal(slot);
                    opaque.CleanUpNativeData(method);
                    Require(summed && sum == frame.mMethodChecksum, name + " checksum of a written frame");
                }
                var snapshot = typeof(TaskControlBridge).GetMethod("Inspect", hidden).Invoke(null, new object[] { 61UL });
                var frames = (SavedTaskFrame[])snapshot.GetType().GetField("Frames", hidden).GetValue(snapshot);
                frames = frames.Select(frame => new SavedTaskFrame(frame.Method, frame.Word, frame.This,
                    (object[])frame.Values.Clone(), frame.Evaluation)).ToArray();
                var find = typeof(AssemblyRewriter).Assembly.GetType("OpenHood.Compat.SavedTaskLayout").GetMethod("Find", hidden);
                string reason;
                stack = SavedTaskStack.Create(frames, candidate =>
                    (MethodDefinition)find.Invoke(null, new object[] { candidate }), out reason);
                Require(stack != null, name + " restore: " + reason);
            }
            finally
            {
                Console.SetError(error);
                Call("Resume", IntPtr.Zero, IntPtr.Zero);
                opaque.CleanUpNativeData(context);
            }
            throw new OperationCanceledException("the session ends");
        };
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, save);
        string ended = OnThread(() => worker.GetType().GetMethod("Simulate").Invoke(worker, null));
        for (int wait = 1; refusal == null && wait <= waits; ++wait)
        {
            Require(ended == "the session ends", name + " wait " + wait + ": " + ended);
            var next = stack;
            ended = OnThread(next.Run);
        }
        Require(ended == null, name + " ends: " + ended);
        return (string)act.GetType().GetField("Log").GetValue(act);
    }

    public static void Main()
    {
        Require(AssemblyRewriter.TryGetSavedMethodChecksum(typeof(FrameWorker).GetMethod("Simulate"), out original),
            "initial checksum");
        byte[] source;
        using (var assembly = AssemblyDefinition.ReadAssembly(typeof(FrameWorker).Assembly.Location))
        using (var stream = new MemoryStream())
        {
            assembly.Name.Name = "Sims3GameplaySystems";
            assembly.Write(stream);
            source = stream.ToArray();
        }
        Require(AssemblyRewriter.RegisterDependency(source), "registered layout");
        var rewritten = AssemblyRewriter.Rewrite(source);
        using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
        {
            var rows = new StringBuilder();
            foreach (var method in assembly.MainModule.GetType("ScriptCore.TaskControl").Methods.Where(m => m.IsPInvokeImpl))
                rows.AppendLine(assembly.Name.Name + "\t" + method.MetadataToken.ToInt32() + "\talias_" + method.Name);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(rows.ToString()));
            rewritten = PInvokeRedirect.Rewrite(rewritten);
            Require(PInvokeRedirect.Clear(), "all task imports rewritten");
        }
        using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
        {
            var methods = assembly.MainModule.GetType("ScriptCore.TaskControl").Methods;
            foreach (var import in methods.Where(m => m.IsPInvokeImpl))
                Require(import.Parameters.Count(p => p.MarshalInfo is CustomMarshalInfo) == 1, "opaque context or method");
            Require(methods.Single(m => m.Name == "GetTaskContext").Body.Instructions.Any(i => i.OpCode == OpCodes.Stobj),
                "copy boxed output back to caller");
        }
        var loaded = Assembly.Load(rewritten);
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, (Action<uint>)Inspect);
        var worker = Activator.CreateInstance(loaded.GetType("FrameWorker"));
        worker.GetType().GetMethod("Simulate").Invoke(worker, null);
        Require((int)worker.GetType().GetField("Result").GetValue(worker) == 182, "callee write after restored local");
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, null);
        replay.Run();
        Require((int)worker.GetType().GetField("Result").GetValue(worker) == 128, "replay without repeating the sleep");
        var snapshot = typeof(TaskFrameCapture).GetMethod("Snapshot", BindingFlags.Static | BindingFlags.NonPublic);
        bool handled = false;
        Action<uint> interrupt = ticks =>
        {
            if (ticks == 10)
                throw new InvalidOperationException("interrupt nested call");
            var active = (Array)snapshot.Invoke(null, new object[] { false });
            Require(ticks == 11 && active.Length == 1, "catch removed the interrupted call and its child");
            handled = true;
        };
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, interrupt);
        var catching = Activator.CreateInstance(loaded.GetType("CatchingWorker"));
        catching.GetType().GetMethod("Simulate").Invoke(catching, null);
        Require(handled && snapshot.Invoke(null, new object[] { true }) == null, "no abandoned frame after catch");
        string log = RunWithSaves(loaded, "PlainAct", 3, null);
        Require(log == "[012]", "a stack through a virtual Run: " + log);
        log = RunWithSaves(loaded, "DelegateAct", 3, null);
        Require(log == "[sFast0sFast1sFast2]", "a stack through a generic loop and a delegate: " + log);
        log = RunWithSaves(loaded, "RestAct", 2, null);
        Require(log == "[rr]", "a stack through a call on a type parameter: " + log);
        // What cannot continue is refused by name and never saved short.
        RunWithSaves(loaded, "ListAct", 0, "LoopStep.Invoke: a position inside a delegate list");
        RunWithSaves(loaded, "StructAct", 0, "Walk.Go");
        RunWithSaves(loaded, "QueryAct", 0, "WaitingQuery.Rest");
        Require(AssemblyRewriter.ClearDependencies(), "release input metadata");
    }
}
