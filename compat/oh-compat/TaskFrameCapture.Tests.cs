using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Serialization.Formatters.Binary;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

namespace Sims3.Gameplay.ActorSystems
{
    [Flags]
    public enum ReactionSpeed { ImmediateWithoutOverlay = 2, NowOrLater = 5 }
}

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
[Serializable]
public abstract class Act
{
    public string Log = "";
    public abstract bool Run();
    public bool Perform()
    {
        Log += "[";
        bool result = false;
        try { result = Run(); }
        finally { Log += result ? "]" : "!"; }
        return result;
    }
}

public interface IRest { void Rest(int ticks); }
[Serializable]
public sealed class Chair : IRest
{
    public void Rest(int ticks) { Sims3.SimIFace.Simulator.Sleep((uint)ticks); }
}

[Serializable]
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

[Serializable]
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

[Serializable]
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

[Serializable]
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

// A gesture in a talk of a group, which the talk waits for.
[Serializable]
public sealed class GestureAct : Act
{
    private bool PlayReaction(int kind, object at, bool wait, object done)
    {
        if (wait) Sims3.SimIFace.Simulator.Sleep(20);
        return wait;
    }
    private bool PlayReaction(int kind, object at, bool wait) { return PlayReaction(kind, at, wait, null); }
    public bool Greet() { return PlayReaction(1, null, false); }
    private bool Cheer() { return PlayReaction(1, null, true); }
    public override bool Run()
    {
        bool played = Cheer();
        Log += "g";
        return played;
    }
}

// A reaction of a Sim, whose speed decides whether the interaction that asks for it waits.
[Serializable]
public sealed class ReactionAct : Act
{
    private bool PlayReaction(int kind, Sims3.Gameplay.ActorSystems.ReactionSpeed speed)
    {
        if ((speed & Sims3.Gameplay.ActorSystems.ReactionSpeed.ImmediateWithoutOverlay) != 0)
            Sims3.SimIFace.Simulator.Sleep(20);
        return true;
    }
    public bool Queue() { return PlayReaction(1, Sims3.Gameplay.ActorSystems.ReactionSpeed.NowOrLater); }
    private bool Choose(bool now)
    {
        return PlayReaction(1, now ? Sims3.Gameplay.ActorSystems.ReactionSpeed.ImmediateWithoutOverlay
            : Sims3.Gameplay.ActorSystems.ReactionSpeed.NowOrLater);
    }
    public override bool Run()
    {
        PlayReaction(1, Sims3.Gameplay.ActorSystems.ReactionSpeed.ImmediateWithoutOverlay);
        Log += "r";
        Choose(true);
        Log += "c";
        return Queue();
    }
}

// Waits in the places where the original refuses them, and next to those places.
public sealed class RefusedWaits
{
    private sealed class Built
    {
        internal Built(uint ticks) { Sims3.SimIFace.Simulator.Sleep(ticks); }
    }

    private static void Rest(uint ticks) { Sims3.SimIFace.Simulator.Sleep(ticks); }
    // A name that the capture does not follow for a save.
    private static void Cleanup(uint ticks) { Rest(ticks); }

    private static void Leave(bool fail)
    {
        try
        {
            Rest(1);
            if (fail)
                throw new InvalidOperationException();
        }
        finally { Rest(fail ? 2u : 102u); Cleanup(fail ? 2u : 102u); }
        Rest(3);
    }

    public void Simulate()
    {
        for (int lap = 0; lap < 4; ++lap)
        {
            try { Leave(lap % 2 == 1); }
            catch (InvalidOperationException) { Rest(4); }
        }
        new Built(105);
        try { Rest(6); }
        finally
        {
            try { Rest(107); }
            finally { Rest(108); }
            Rest(109);
        }
        Rest(10);
    }
}

// An action that runs two more through the same guarded method: one that never waits, one that does.
[Serializable]
public sealed class NestedAct : Act
{
    private readonly bool waits;
    private readonly Act[] next;
    public NestedAct() : this(true, new NestedAct(false, new Act[0]), new NestedAct(true, new Act[0])) { }
    private NestedAct(bool waits, params Act[] next) { this.waits = waits; this.next = next; }
    public override bool Run()
    {
        if (waits)
            Sims3.SimIFace.Simulator.Sleep(20);
        for (int index = 0; index < next.Length; ++index)
        {
            next[index].Perform();
            Log += next[index].Log;
            Sims3.SimIFace.Simulator.Sleep(20);
            Log += index;
        }
        return true;
    }
}

// Every level waits after its own finally, while the levels above it are pending.
public sealed class RecursiveAct : Act
{
    private void Descend(int level)
    {
        try
        {
            if (level > 0)
                Descend(level - 1);
        }
        finally { Log += "f"; }
        Sims3.SimIFace.Simulator.Sleep(20);
        Log += level;
    }
    public override bool Run() { Descend(2); return true; }
}

// The exception leaves two followed calls below a name that is not followed.
public sealed class CaughtAct : Act
{
    private static void Deny(bool rest)
    {
        if (rest)
            Sims3.SimIFace.Simulator.Sleep(20);
        throw new InvalidOperationException();
    }
    private static bool Check(bool rest) { Deny(rest); return true; }
    private static bool Test() { return Check(false); }
    public override bool Run()
    {
        try { Test(); }
        catch (InvalidOperationException) { Log += "c"; }
        Sims3.SimIFace.Simulator.Sleep(20);
        return true;
    }
}

[Serializable]
public sealed class GenericMethodAct : Act
{
    private T Rest<T>(T place) where T : class, IRest
    {
        T kept = place;
        place.Rest(20);
        Log += typeof(T).Name;
        return kept;
    }
    public override bool Run() { return Rest(new Chair()) != null; }
}

public delegate void NarrowStep(uint all, ushort word, byte part, sbyte sign, char mark, bool flag);
public sealed class NarrowAct : Act
{
    private void Step(uint all, ushort word, byte part, sbyte sign, char mark, bool flag)
    {
        Sims3.SimIFace.Simulator.Sleep(20);
        Log += all + "," + word + "," + part + "," + sign + "," + (int)mark + "," + flag;
    }
    public override bool Run()
    {
        NarrowStep step = Step;
        step(uint.MaxValue, ushort.MaxValue, byte.MaxValue, -1, char.MaxValue, true);
        return true;
    }
}

public delegate void NineStep(int a, int b, int c, int d, int e, int f, int g, int h, int i);
public sealed class NineAct : Act
{
    private void Step(int a, int b, int c, int d, int e, int f, int g, int h, int i)
    {
        Sims3.SimIFace.Simulator.Sleep(20);
    }
    public override bool Run() { NineStep step = Step; step(1, 2, 3, 4, 5, 6, 7, 8, 9); return true; }
}

public static class Shelf<T>
{
    public static void Rest(T item) { Sims3.SimIFace.Simulator.Sleep(20); }
}
public sealed class ShelfAct : Act
{
    public override bool Run() { Shelf<Act>.Rest(this); return true; }
}

// The base implementation of the method behind the delegate does not wait.
public delegate void BasicStep();
public abstract class BasicAct : Act
{
    protected virtual void Step() { }
    public override bool Run() { BasicStep step = Step; step(); return true; }
}
public sealed class OverridingAct : BasicAct
{
    protected override void Step() { Sims3.SimIFace.Simulator.Sleep(20); Log += "o"; }
}

[Serializable]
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

    private static IntPtr Call(string operation, IntPtr a, IntPtr b, uint native = 0)
    {
        var kind = Enum.Parse(invoke.GetParameters()[0].ParameterType, operation);
        return (IntPtr)invoke.Invoke(null, new object[] { kind, 61UL, a, b, 5, native });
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

    private const string Saved = "the session ends";
    private static readonly System.Threading.AutoResetEvent stopped = new System.Threading.AutoResetEvent(false);
    private static string outcome;

    // A saved session ends at its wait. An exception would run the handlers of the waiting methods.
    private static void EndSession()
    {
        outcome = Saved;
        stopped.Set();
        System.Threading.Thread.Sleep(System.Threading.Timeout.Infinite);
    }

    private static string OnThread(Action action)
    {
        new System.Threading.Thread(() =>
        {
            string ended = null;
            try { action(); }
            catch (Exception caught) { ended = (caught.InnerException ?? caught).Message; }
            outcome = ended;
            stopped.Set();
        }) { IsBackground = true }.Start();
        stopped.WaitOne();
        return outcome;
    }

    private const BindingFlags Hidden = BindingFlags.Static | BindingFlags.Instance | BindingFlags.NonPublic;

    private static SavedTaskFrame[] SavedFrames()
    {
        var snapshot = typeof(TaskControlBridge).GetMethod("Inspect", Hidden).Invoke(null, new object[] { 61UL });
        var frames = (SavedTaskFrame[])snapshot.GetType().GetField("Frames", Hidden).GetValue(snapshot);
        return frames.Select(frame => new SavedTaskFrame(frame.Method, frame.Word, frame.This,
            (object[])frame.Values.Clone(), frame.Evaluation)).ToArray();
    }

    private static SavedTaskStack Restore(string name, SavedTaskFrame[] frames)
    {
        var find = typeof(AssemblyRewriter).Assembly.GetType("OpenHood.Compat.SavedTaskLayout").GetMethod("Find", Hidden);
        string reason;
        var stack = SavedTaskStack.Create(frames, candidate =>
            (MethodDefinition)find.Invoke(null, new object[] { candidate }), out reason);
        Require(stack != null, name + " restore: " + reason);
        return stack;
    }

    // A file holds a method by type and definition, and the values as one graph.
    private static void WriteFile(string path, SavedTaskFrame[] frames)
    {
        var graph = frames.Select(frame => new object[]
        {
            frame.Method.DeclaringType, frame.Method.MetadataToken,
            frame.Method.IsGenericMethod ? frame.Method.GetGenericArguments() : null,
            frame.Word, frame.This, frame.Values, frame.Evaluation
        }).ToArray();
        using (var file = File.Create(path))
            new BinaryFormatter().Serialize(file, graph);
    }

    private static SavedTaskFrame[] ReadFile(string path)
    {
        object[][] graph;
        using (var file = File.OpenRead(path))
            graph = (object[][])new BinaryFormatter().Deserialize(file);
        var resolve = typeof(SavedTaskResume).GetMethod("ResolveMethod", Hidden);
        return graph.Select(frame =>
        {
            var type = (Type)frame[0];
            MethodBase named = type.GetMethods(Hidden | BindingFlags.Public | BindingFlags.DeclaredOnly)
                .Single(method => method.MetadataToken == (int)frame[1]);
            if (frame[2] != null)
                named = ((MethodInfo)named).MakeGenericMethod((Type[])frame[2]);
            // The game's reader passes on only the handle and the receiver.
            var found = (MethodBase)resolve.Invoke(null, new object[] { named.MethodHandle, frame[4] });
            Require(found != null && found.DeclaringType == type && found.ToString() == named.ToString(),
                "a fresh process finds " + type + "." + named.Name + " as " + found);
            return new SavedTaskFrame(found, (uint)frame[3], frame[4], (object[])frame[5], (object[])frame[6]);
        }).ToArray();
    }

    // One session: start the action or load it from the file, then end at the next wait or with the action.
    private static void Session(Assembly loaded, string name, string path)
    {
        AppDomain.CurrentDomain.AssemblyResolve += (sender, args) =>
            new AssemblyName(args.Name).Name == loaded.GetName().Name ? loaded : null;
        SavedTaskFrame[] next = null;
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, (Action<uint>)(ticks =>
        {
            Require(Call("Capture", IntPtr.Zero, IntPtr.Zero) != IntPtr.Zero, name + " capture");
            next = SavedFrames();
            EndSession();
        }));
        object worker;
        Action run;
        if (File.Exists(path))
        {
            var frames = ReadFile(path);
            worker = frames[0].This;
            run = Restore(name, frames).Run;
        }
        else
        {
            worker = Activator.CreateInstance(loaded.GetType("ActWorker"));
            worker.GetType().GetField("Act").SetValue(worker, Activator.CreateInstance(loaded.GetType(name)));
            run = (Action)Delegate.CreateDelegate(typeof(Action), worker, "Simulate");
        }
        string ended = OnThread(run);
        Require(ended == null || ended == Saved, name + ": " + ended);
        if (ended == Saved)
            WriteFile(path, next);
        else
            File.Delete(path);
        var act = worker.GetType().GetField("Act").GetValue(worker);
        Console.WriteLine(act.GetType().GetField("Log").GetValue(act));
    }

    // A start that finds rewritten images rewrites nothing: it loads them with the exported state.
    private static Assembly LoadKept(string path)
    {
        byte[] source = Named("SomeScriptMod");
        string image = path + ".image", state = path + ".state";
        if (!File.Exists(image))
        {
            Require(AssemblyRewriter.RegisterDependency(source), "registered layout");
            File.WriteAllBytes(image, Redirected(AssemblyRewriter.Rewrite(source)));
            File.WriteAllBytes(state, RewriteState.Export());
        }
        else
        {
            Require(RewriteState.RegisterOriginal(source), "registered original");
            byte[] exported = File.ReadAllBytes(state);
            Require(!RewriteState.Import(exported.Take(exported.Length - 1).ToArray()), "a cut state is refused");
            Require(!RewriteState.Import(exported.Concat(new byte[1]).ToArray()), "a longer state is refused");
            Require(RewriteState.Import(exported), "a refused state changed nothing");
            Require(RewriteState.Export().SequenceEqual(exported), "the state came back whole");
            Require(!RewriteState.Import(exported), "a state does not replace another");
        }
        return Assembly.Load(File.ReadAllBytes(image));
    }

    private static byte[] Redirected(byte[] rewritten)
    {
        using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
        {
            var rows = new StringBuilder();
            foreach (var method in assembly.MainModule.GetType("ScriptCore.TaskControl").Methods.Where(m => m.IsPInvokeImpl))
                rows.AppendLine(assembly.Name.Name + "\t" + method.MetadataToken.ToInt32() + "\talias_" + method.Name);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(rows.ToString()));
            rewritten = PInvokeRedirect.Rewrite(rewritten);
            Require(PInvokeRedirect.Clear(), "all task imports rewritten");
            return rewritten;
        }
    }

    private static void KeptByFile(string name, int waits, string expected, bool images = false)
    {
        string path = Path.GetTempFileName();
        File.Delete(path);
        try
        {
            string log = null;
            for (int session = 0; session <= waits; ++session)
            {
                Require(session == 0 || File.Exists(path), name + " ends before session " + session);
                var start = new ProcessStartInfo(Process.GetCurrentProcess().MainModule.FileName,
                    "\"" + typeof(FrameWorker).Assembly.Location + "\" " + name + " \"" + path + "\"" + (images ? " images" : ""))
                    { UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true };
                using (var process = Process.Start(start))
                {
                    var errors = process.StandardError.ReadToEndAsync();
                    log = process.StandardOutput.ReadToEnd().Trim();
                    process.WaitForExit();
                    Require(process.ExitCode == 0, name + " session " + session + ": " + log + errors.Result);
                }
            }
            Require(!File.Exists(path) && log == expected, name + " by file did " + log);
        }
        catch (InvalidOperationException error) { failures.Add(error.Message); }
        finally
        {
            foreach (string file in new[] { path, path + ".image", path + ".state" })
                File.Delete(file);
        }
    }

    // Runs an action that is saved and loaded at every wait, as if the player did so each time.
    // The save code drops a stack that waits inside a native call. The log names it once, whatever else it lacks.
    private static void NamesNativeWaitOnce(string name, bool complete)
    {
        var context = opaque.MarshalManagedToNative(new ScriptCore.TaskContext());
        var error = Console.Error;
        var log = new StringWriter();
        Console.SetError(log);
        try { Call("Get", context, IntPtr.Zero, 1); }
        finally
        {
            Console.SetError(error);
            opaque.CleanUpNativeData(context);
        }
        string text = log.ToString();
        Require(text.Split(new[] { "SAVED_TASK_NOT_KEPT object " }, StringSplitOptions.None).Length == 2,
            name + " named once: " + text);
        Require(!complete || text.Contains(": a wait inside a native call"), name + " native wait: " + text);
    }

    private static string RunWithSaves(Assembly loaded, string name, int waits, string refusal)
    {
        var worker = Activator.CreateInstance(loaded.GetType("ActWorker"));
        var act = Activator.CreateInstance(loaded.GetType(name));
        worker.GetType().GetField("Act").SetValue(worker, act);
        SavedTaskFrame[] frames = null;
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
                NamesNativeWaitOnce(name, refusal == null);
                if (!kept)
                    return;
                frames = SavedFrames();
                var described = ((ScriptCore.TaskContext)opaque.MarshalNativeToManaged(context)).mFrames;
                Require(described.Length == frames.Length, name + " frame count");
                // The game's writer has only the handle of each frame.
                foreach (var frame in described)
                {
                    var method = opaque.MarshalManagedToNative(frame.mMethodHandle);
                    var slot = Marshal.AllocHGlobal(4);
                    bool summed = Call("Checksum", method, slot) != IntPtr.Zero;
                    uint sum = unchecked((uint)Marshal.ReadInt32(slot));
                    Marshal.FreeHGlobal(slot);
                    opaque.CleanUpNativeData(method);
                    Require(summed && sum == frame.mMethodChecksum, name + " checksum of a written frame");
                }
            }
            finally
            {
                Console.SetError(error);
                Call("Resume", IntPtr.Zero, IntPtr.Zero);
                opaque.CleanUpNativeData(context);
            }
            EndSession();
        };
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, save);
        string ended = OnThread(() => worker.GetType().GetMethod("Simulate").Invoke(worker, null));
        for (int wait = 1; refusal == null && wait <= waits; ++wait)
        {
            Require(ended == Saved, name + " wait " + wait + ": " + ended);
            ended = OnThread(Restore(name, frames).Run);
        }
        Require(ended == null, name + " ends: " + ended);
        return (string)act.GetType().GetField("Log").GetValue(act);
    }

    private static readonly List<string> failures = new List<string>();

    private static void Kept(Assembly loaded, string name, int waits, string expected)
    {
        try
        {
            string log = RunWithSaves(loaded, name, waits, null);
            Require(log == expected, name + " did " + log);
        }
        catch (InvalidOperationException error) { failures.Add(error.Message); }
    }

    private static void Refused(Assembly loaded, string name, string refusal)
    {
        try { RunWithSaves(loaded, name, 0, refusal); }
        catch (InvalidOperationException error) { failures.Add(error.Message); }
    }

    private static byte[] Named(string name)
    {
        using (var assembly = AssemblyDefinition.ReadAssembly(typeof(FrameWorker).Assembly.Location))
        using (var stream = new MemoryStream())
        {
            assembly.Name.Name = name;
            assembly.Write(stream);
            return stream.ToArray();
        }
    }

    // Two bodies that Mono never compiles: a call and a function pointer whose method does not exist.
    private static byte[] Damaged(string name, bool pointer)
    {
        // Built at run time, so that this method does not hold the same bytes.
        int marker = Convert.ToInt32("0A654321", 16);
        byte[] image;
        using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(Named(name))))
        using (var stream = new MemoryStream())
        {
            var module = assembly.MainModule;
            module.Mvid = Guid.NewGuid();
            var broken = new MethodDefinition("Broken", Mono.Cecil.MethodAttributes.Public
                | Mono.Cecil.MethodAttributes.Static, module.TypeSystem.Void);
            var il = broken.Body.GetILProcessor();
            il.Emit(OpCodes.Ldnull);
            il.Emit(OpCodes.Nop);
            il.Emit(OpCodes.Ldc_I4, marker);
            il.Emit(OpCodes.Newobj, module.ImportReference(typeof(Action).GetConstructors()[0]));
            il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);
            module.GetType("FrameWorker").Methods.Add(broken);
            assembly.Write(stream);
            image = stream.ToArray();
        }
        byte[] load = new byte[] { 0x20 }.Concat(BitConverter.GetBytes(marker)).ToArray();
        int at = Enumerable.Range(1, image.Length - load.Length)
            .Single(start => load.Select((value, i) => image[start + i] == value).All(same => same));
        if (pointer)
            image[at - 1] = 0xFE;
        image[at] = pointer ? (byte)0x06 : (byte)0x28;
        return image;
    }

    private static void KeepsDamagedMods()
    {
        var error = Console.Error;
        foreach (bool pointer in new[] { true, false })
        {
            string name = pointer ? "DamagedPointerMod" : "DamagedCallMod";
            var log = new StringWriter();
            Console.SetError(log);
            byte[] damaged = Damaged(name, pointer);
            byte[] kept, healthy;
            try
            {
                Require(AssemblyRewriter.RegisterDependency(damaged), "registered damaged mod");
                // The first rewrite reads every registered assembly.
                healthy = AssemblyRewriter.Rewrite(Named("HealthyMod"));
                kept = AssemblyRewriter.Rewrite(damaged);
                AssemblyRewriter.Rewrite(damaged);
            }
            finally { Console.SetError(error); }
            Require(Captures(healthy), "a damaged mod does not stop another one");
            Require(kept.SequenceEqual(damaged), "a damaged mod keeps its own image");
            Require(log.ToString().Split(new[] { name }, StringSplitOptions.None).Length == 2, "one line for " + name);
            using (var module = ModuleDefinition.ReadModule(new MemoryStream(damaged)))
                foreach (var method in module.GetType("FrameWorker").Methods)
                    Require(LoadedOffsets(method) == null, "no offset map for an image that kept its code");

            string refusal = null;
            try { AssemblyRewriter.Rewrite(Damaged("Sims3StoreObjects", pointer)); }
            catch (InvalidOperationException stopped) { refusal = stopped.Message; }
            Require(refusal != null && refusal.Contains("Sims3StoreObjects"), "an assembly of the game stops the start");
            Require(RewriteState.Export().Length == 0, "images beside an unread mod are not kept");
        }
    }

    private static object LoadedOffsets(MethodDefinition method)
    {
        return typeof(AssemblyRewriter).Assembly.GetType("OpenHood.Compat.TaskFrameCapture", true)
            .GetMethod("Map", BindingFlags.NonPublic | BindingFlags.Static).Invoke(null, new object[] { method });
    }

    private static bool Captures(byte[] image)
    {
        using (var module = ModuleDefinition.ReadModule(new MemoryStream(image)))
            return module.GetType("FrameWorker").Methods.Where(m => m.HasBody).SelectMany(m => m.Body.Instructions)
                .Any(i => i.Operand is MethodReference
                    && ((MethodReference)i.Operand).DeclaringType.FullName == "OpenHood.Compat.TaskFrameCapture");
    }

    public static void Main(string[] args)
    {
        Require(AssemblyRewriter.TryGetSavedMethodChecksum(typeof(FrameWorker).GetMethod("Simulate"), out original),
            "initial checksum");
        if (args.Length == 3)
        {
            Session(LoadKept(args[1]), args[0], args[1]);
            return;
        }
        Require(!Captures(AssemblyRewriter.Rewrite(Named("UI"))), "the interface keeps its code");
        KeepsDamagedMods();
        byte[] source = Named("SomeScriptMod");
        Require(AssemblyRewriter.RegisterDependency(source), "registered layout");
        var rewritten = AssemblyRewriter.Rewrite(source);
        Require(Captures(rewritten), "a script assembly of any name is captured");
        rewritten = Redirected(rewritten);
        using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
        {
            var methods = assembly.MainModule.GetType("ScriptCore.TaskControl").Methods;
            Func<string, string, bool> capturedIn = (type, name) => assembly.MainModule.GetType(type).Methods
                .Single(m => m.Name == name).Body.Instructions.Any(i => i.OpCode == OpCodes.Call
                    && ((MethodReference)i.Operand).DeclaringType.Name == "TaskFrameCapture");
            Func<string, bool> captured = name => capturedIn("GestureAct", name);
            Require(captured("Cheer"), "a gesture that can wait");
            Require(!captured("Greet"), "the short form that most of the game calls stays as it was");
            Require(captured("Run"), "and its caller, which waits with it");
            Require(capturedIn("ReactionAct", "Run"), "a reaction that runs inside its caller");
            Require(capturedIn("ReactionAct", "Choose"), "a reaction whose speed is chosen before the call");
            Require(!capturedIn("ReactionAct", "Queue"), "a reaction that is queued stays as it was");
            foreach (var import in methods.Where(m => m.IsPInvokeImpl))
                Require(import.Parameters.Count(p => p.MarshalInfo is CustomMarshalInfo) == 1, "opaque context or method");
            Require(methods.Single(m => m.Name == "GetTaskContext").Body.Instructions.Any(i => i.OpCode == OpCodes.Stobj),
                "copy boxed output back to caller");
        }
        var loaded = Assembly.Load(rewritten);
        if (args.Length == 2)
        {
            Session(loaded, args[0], args[1]);
            return;
        }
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
        var refuses = typeof(TaskFrameCapture).GetMethod("RefusesWait", BindingFlags.Static | BindingFlags.NonPublic);
        var order = new List<string>();
        loaded.GetType("Sims3.SimIFace.Simulator").GetField("OnSleep").SetValue(null, (Action<uint>)(ticks =>
        {
            order.Add(ticks.ToString());
            Require((bool)refuses.Invoke(null, null) == ticks > 100, "the original lets nothing wait at " + ticks);
        }));
        var refused = Activator.CreateInstance(loaded.GetType("RefusedWaits"));
        refused.GetType().GetMethod("Simulate").Invoke(refused, null);
        Require(string.Join(",", order.ToArray()) == "1,102,102,3,1,2,2,4,1,102,102,3,1,2,2,4,105,6,107,108,109,10",
            "every wait ran: " + string.Join(",", order.ToArray()));
        // An object that a script creates runs inside that call. The creator may wait again after it.
        var create = typeof(ManagedTaskBridge).GetMethod("RunCreation", BindingFlags.Static | BindingFlags.NonPublic);
        Func<Func<bool>, object> creation = body => create.Invoke(null, new object[] { body });
        Require(!ManagedTaskBridge.RefusesWait(true), "a script may wait");
        creation(() =>
        {
            creation(() => ManagedTaskBridge.RefusesWait(false));
            Require(ManagedTaskBridge.RefusesWait(false), "a created script may not, also after it created another");
            return true;
        });
        Require(!ManagedTaskBridge.RefusesWait(true), "its creator still may");
        Kept(loaded, "PlainAct", 3, "[012]");
        Kept(loaded, "DelegateAct", 3, "[sFast0sFast1sFast2]");
        Kept(loaded, "RestAct", 2, "[rr]");
        Kept(loaded, "NestedAct", 4, "[[]0[]1]");
        Kept(loaded, "RecursiveAct", 3, "[f0f1f2]");
        Kept(loaded, "CaughtAct", 1, "[c]");
        Kept(loaded, "GenericMethodAct", 1, "[Chair]");
        Kept(loaded, "NarrowAct", 1, "[4294967295,65535,255,-1,65535,True]");
        Kept(loaded, "OverridingAct", 1, "[o]");
        Kept(loaded, "GestureAct", 1, "[g]");
        Kept(loaded, "ReactionAct", 2, "[rc]");
        // The same with a new process after every save.
        KeptByFile("DelegateAct", 3, "[sFast0sFast1sFast2]");
        KeptByFile("RestAct", 2, "[rr]");
        KeptByFile("NestedAct", 4, "[[]0[]1]");
        KeptByFile("GenericMethodAct", 1, "[Chair]");
        // Every process after the first takes the rewritten images and their state from files.
        KeptByFile("DelegateAct", 3, "[sFast0sFast1sFast2]", true);
        KeptByFile("NestedAct", 4, "[[]0[]1]", true);
        // What cannot continue is refused by name and never saved short.
        Refused(loaded, "ListAct", "LoopStep.Invoke: a position inside a delegate list");
        Refused(loaded, "StructAct", "Walk.Go");
        Refused(loaded, "QueryAct", "WaitingQuery.Rest");
        Refused(loaded, "NineAct", "NineStep.Invoke: a delegate with 9 parameters");
        Refused(loaded, "ShelfAct", ".Rest: a static method of a generic type");
        Require(failures.Count == 0, string.Join(Environment.NewLine, failures));
        Require(AssemblyRewriter.ClearDependencies(), "release input metadata");
    }
}
