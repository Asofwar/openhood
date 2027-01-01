using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

namespace Sims3.SimIFace
{
    // The resume path recognizes the leaf wait by this name.
    public static class Simulator
    {
        public static int Sleeps;

        public static void Sleep(uint ticks)
        {
            ++Sleeps;
        }
    }
}

namespace StackFixture
{
    public static class Journal
    {
        public static readonly List<string> Lines = new List<string>();
    }

    public abstract class Actor
    {
        public abstract int Step(int round, ref long total);
    }

    public sealed class Walker : Actor
    {
        public override int Step(int round, ref long total)
        {
            string note = "start";
            long count = round * 10;
            try
            {
                for (int index = 0; index < 3; ++index)
                {
                    note = "loop" + index;
                    Wait(count + index);
                    total += index;
                }
            }
            finally
            {
                Journal.Lines.Add("finally " + note);
            }
            return (int)count;
        }

        public static void Wait(long ticks)
        {
            int left = (int)ticks;
            Sims3.SimIFace.Simulator.Sleep((uint)left);
            Journal.Lines.Add("woke " + left);
        }

        public static void Named()
        {
            object day = DayOfWeek.Monday;
            Wait(4);
            Journal.Lines.Add("named " + day);
        }

        public static void Guarded()
        {
            try
            {
                throw new InvalidOperationException();
            }
            catch (InvalidOperationException)
            {
                Wait(1);
            }
        }
    }

    public sealed class Holder<T> : Actor where T : class
    {
        public T Item;

        public override int Step(int round, ref long total)
        {
            T seen = Item;
            Walker.Wait(round);
            Journal.Lines.Add("holder " + seen);
            return round;
        }
    }

    public struct Lap
    {
        public float Time;
        public float Delta;
    }

    public delegate void LapHandler(Runner runner, Lap lap);
    public delegate int CountHandler(int value, ref long total);

    public sealed class Runner
    {
        public LapHandler Handler;
        public CountHandler Counter;

        public void Simulate()
        {
            Handler(this, new Lap());
            Journal.Lines.Add("after handler");
        }

        public void Count()
        {
            long total = 0;
            int result = Counter(1, ref total);
            Journal.Lines.Add("count " + result + " total " + total);
        }

        public void OnLap(Runner runner, Lap lap)
        {
            Walker.Wait(3);
            Journal.Lines.Add("lap " + lap.Time + " " + (runner == this));
        }

        public static void OnStaticLap(Runner runner, Lap lap)
        {
            Walker.Wait(3);
            Journal.Lines.Add("static lap " + lap.Time);
        }

        public int OnCount(int value, ref long total)
        {
            Walker.Wait(3);
            total += value;
            return value + 1;
        }
    }

    public sealed class Root
    {
        public Actor Target;
        public int Last;

        public void Simulate()
        {
            long total = 0;
            int rounds = 0;
            while (rounds < 2)
            {
                Last = Target.Step(rounds, ref total);
                Journal.Lines.Add("result " + Last);
                ++rounds;
            }
            Journal.Lines.Add("total " + total);
        }
    }
}

public static class SavedTaskStackTests
{
    private static ModuleDefinition module;

    public static int Main()
    {
        module = ModuleDefinition.ReadModule(typeof(SavedTaskStackTests).Assembly.Location);
        ContinuesNestedFramesWithReferencesAndFinally();
        ContinuesGenericFrame();
        ContinuesDelegateInvocations();
        ContinuesWordOfEarlierSave();
        RejectsUnsupportedFrames();
        ReadsEachBodyOnce();
        return 0;
    }

    private static void ContinuesNestedFramesWithReferencesAndFinally()
    {
        var walker = new StackFixture.Walker();
        var root = new StackFixture.Root { Target = walker };
        var simulate = typeof(StackFixture.Root).GetMethod("Simulate");
        var step = typeof(StackFixture.Walker).GetMethod("Step");
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");

        var rootValues = Locals(simulate, 0, new Dictionary<Type, object> { { typeof(long), 5L }, { typeof(int), 1 } });
        int totalSlot = Slot(simulate, 0, typeof(long));
        var stepValues = Locals(step, 2, new Dictionary<Type, object>
            { { typeof(string), "loop1" }, { typeof(long), 10L }, { typeof(int), 1 } });
        stepValues[0] = 1;
        stepValues[1] = new SavedTaskReference(0, totalSlot);
        var waitValues = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 11 } });
        waitValues[0] = 11L;

        var frames = new[]
        {
            new SavedTaskFrame(simulate, WordAfter(simulate, "Step"), root, rootValues, new object[] { root }),
            new SavedTaskFrame(step, WordAfter(step, "Wait"), walker, stepValues, null),
            new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, waitValues, null),
        };
        string reason;
        Require(SavedTaskStack.Create(new[] { frames[0], frames[2] }, Original, out reason) == null
            && reason.Contains("does not reach the next frame: ") && reason.Contains("Actor.Step")
            && reason.Contains(", no object, next ") && reason.EndsWith("Walker.Wait"),
            "a missing frame is named with its neighbours: " + reason);
        var stack = SavedTaskStack.Create(frames, Original, out reason);
        Require(stack != null, "the nested stack is accepted: " + reason);

        Sims3.SimIFace.Simulator.Sleeps = 0;
        StackFixture.Journal.Lines.Clear();
        stack.Run();
        Expect(new[] { "woke 11", "woke 12", "finally loop2", "result 10", "total 8" },
            "the leaf, the loop, the finally block and both callers continue");
        Require(Sims3.SimIFace.Simulator.Sleeps == 1, "the saved sleep is not repeated");
        Require(root.Last == 10, "the evaluation stack keeps the receiver of the pending store");

        bool second = false;
        try { stack.Run(); }
        catch (InvalidOperationException) { second = true; }
        Require(second, "a stack runs once");
    }

    private static void ContinuesGenericFrame()
    {
        var holder = new StackFixture.Holder<string> { Item = "unused" };
        var root = new StackFixture.Root { Target = holder };
        var simulate = typeof(StackFixture.Root).GetMethod("Simulate");
        var step = typeof(StackFixture.Holder<string>).GetMethod("Step");
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");
        var rootValues = Locals(simulate, 0, new Dictionary<Type, object> { { typeof(long), 5L }, { typeof(int), 1 } });
        var stepValues = Locals(step, 2, new Dictionary<Type, object> { { typeof(string), "kept" } });
        stepValues[0] = 1;
        stepValues[1] = new SavedTaskReference(0, Slot(simulate, 0, typeof(long)));
        var waitValues = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 1 } });
        waitValues[0] = 1L;
        var frames = new[]
        {
            new SavedTaskFrame(simulate, WordAfter(simulate, "Step"), root, rootValues, new object[] { root }),
            new SavedTaskFrame(step, WordAfter(step, "Wait"), holder, stepValues, null),
            new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, waitValues, null),
        };
        string reason;
        var stack = SavedTaskStack.Create(frames, Original, out reason);
        Require(stack != null, "a frame of a generic type is accepted: " + reason);
        StackFixture.Journal.Lines.Clear();
        stack.Run();
        Expect(new[] { "woke 1", "holder kept", "result 1", "total 5" }, "the generic frame keeps its bound local");

        var entryReference = new[] { frames[1], frames[2] };
        Require(SavedTaskStack.Create(entryReference, Original, out reason) == null && reason.Contains("reference"),
            "an entry frame cannot take a reference: " + reason);
    }

    // The original translator keeps an Invoke frame between a delegate call and its target.
    // Its slots are the parameters, a count, an index, the delegate, a list and the target.
    // A save declares IntPtr without fields, so the count and the index always load as zero.
    private static object[] InvokeSlots(object handler, object target, params object[] arguments)
    {
        return arguments.Concat(new[] { (object)IntPtr.Zero, IntPtr.Zero, handler, null, target }).ToArray();
    }

    private static SavedTaskFrame[] LapFrames(StackFixture.Runner runner, StackFixture.LapHandler saved,
        object[] invokeValues)
    {
        var simulate = typeof(StackFixture.Runner).GetMethod("Simulate");
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");
        var target = saved.Method;
        var values = Locals(target, 2, new Dictionary<Type, object>());
        values[0] = runner;
        values[1] = new StackFixture.Lap { Time = 124 };
        var waitValues = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 3 } });
        waitValues[0] = 3L;
        return new[]
        {
            new SavedTaskFrame(simulate, WordAfter(simulate, "Invoke"), runner,
                Locals(simulate, 0, new Dictionary<Type, object>()), null),
            new SavedTaskFrame(typeof(StackFixture.LapHandler).GetMethod("Invoke"), 178, saved, invokeValues, null),
            new SavedTaskFrame(target, WordAfter(target, "Wait"), target.IsStatic ? null : runner, values, null),
            new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, waitValues, null),
        };
    }

    private static void ContinuesDelegateInvocations()
    {
        string reason;
        uint checksum;
        Require(AssemblyRewriter.TryGetSavedMethodChecksum(typeof(StackFixture.LapHandler).GetMethod("Invoke"), out checksum)
            && checksum == 0x22b7559e, "the checksum of a delegate with two parameters matches the installed game's saves");
        Require(AssemblyRewriter.TryGetSavedMethodChecksum(typeof(StackFixture.CountHandler).GetMethod("Invoke"), out checksum)
            && checksum == 0x324d663e, "a delegate that returns a value has its own checksum");

        var runner = new StackFixture.Runner();
        runner.Handler = runner.OnLap;
        var lap = new StackFixture.Lap { Time = 124 };
        var stack = SavedTaskStack.Create(LapFrames(runner, runner.Handler,
            InvokeSlots(runner.Handler, runner, runner, lap)), Original, out reason);
        Require(stack != null, "a delegate frame is accepted: " + reason);
        StackFixture.Journal.Lines.Clear();
        stack.Run();
        Expect(new[] { "woke 3", "lap 124 True", "after handler" }, "the target and the caller of the delegate continue");

        StackFixture.LapHandler shared = StackFixture.Runner.OnStaticLap;
        stack = SavedTaskStack.Create(LapFrames(runner, shared, InvokeSlots(shared, null, runner, lap)), Original, out reason);
        Require(stack != null, "a static delegate target is accepted: " + reason);
        StackFixture.Journal.Lines.Clear();
        stack.Run();
        Expect(new[] { "woke 3", "static lap 124", "after handler" }, "a static delegate target continues");

        ContinuesDelegateWithReferenceAndResult();

        var list = InvokeSlots(runner.Handler, runner, runner, lap);
        list[5] = new MulticastDelegate[] { runner.Handler };
        Require(SavedTaskStack.Create(LapFrames(runner, runner.Handler, list), Original, out reason) == null
            && reason.Contains("list"), "a position inside a delegate list is rejected: " + reason);
        var both = (StackFixture.LapHandler)Delegate.Combine(shared, runner.Handler);
        Require(SavedTaskStack.Create(LapFrames(runner, both, InvokeSlots(both, runner, runner, lap)), Original, out reason) == null
            && reason.Contains("list"), "a delegate with several targets is rejected: " + reason);
        var other = new StackFixture.Runner();
        Require(SavedTaskStack.Create(LapFrames(runner, runner.Handler, InvokeSlots(runner.Handler, other, runner, lap)),
            Original, out reason) == null && reason.Contains("target"), "another saved target is rejected: " + reason);
        var frames = LapFrames(runner, runner.Handler, InvokeSlots(runner.Handler, runner, runner, lap));
        frames[1] = new SavedTaskFrame(frames[1].Method, 178, shared, InvokeSlots(shared, null, runner, lap), null);
        Require(SavedTaskStack.Create(frames, Original, out reason) == null && reason.Contains("next frame"),
            "a delegate that does not call the next frame is rejected: " + reason);
        Require(SavedTaskStack.Create(new[] { frames[0], frames[1] }, Original, out reason) == null
            && reason.Contains("leaf"), "a delegate frame cannot be the leaf: " + reason);
    }

    private static void ContinuesDelegateWithReferenceAndResult()
    {
        var runner = new StackFixture.Runner();
        runner.Counter = runner.OnCount;
        var count = typeof(StackFixture.Runner).GetMethod("Count");
        var target = typeof(StackFixture.Runner).GetMethod("OnCount");
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");
        var total = new SavedTaskReference(0, Slot(count, 0, typeof(long)));
        var values = Locals(target, 2, new Dictionary<Type, object>());
        values[0] = 7;
        values[1] = total;
        var waitValues = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 3 } });
        waitValues[0] = 3L;
        string reason;
        var stack = SavedTaskStack.Create(new[]
        {
            new SavedTaskFrame(count, WordAfter(count, "Invoke"), runner,
                Locals(count, 0, new Dictionary<Type, object> { { typeof(long), 5L } }), null),
            new SavedTaskFrame(typeof(StackFixture.CountHandler).GetMethod("Invoke"), 1, runner.Counter,
                InvokeSlots(runner.Counter, runner, 1, total), null),
            new SavedTaskFrame(target, WordAfter(target, "Wait"), runner, values, null),
            new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, waitValues, null),
        }, Original, out reason);
        Require(stack != null, "a delegate with a reference and a result is accepted: " + reason);
        StackFixture.Journal.Lines.Clear();
        stack.Run();
        Expect(new[] { "woke 3", "count 8 total 12" }, "the reference and the result pass through the delegate frame");
    }

    // Earlier saves counted no words for the box of an enum that another assembly defines.
    private static void ContinuesWordOfEarlierSave()
    {
        var named = typeof(StackFixture.Walker).GetMethod("Named");
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");
        var namedValues = Locals(named, 0, new Dictionary<Type, object> { { typeof(object), DayOfWeek.Monday } });
        var waitValues = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 4 } });
        waitValues[0] = 4L;
        foreach (uint missing in new uint[] { 0, 2, 1 })
        {
            string reason;
            var stack = SavedTaskStack.Create(new[]
            {
                new SavedTaskFrame(named, WordAfter(named, "Wait") - missing, null, namedValues, null),
                new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, waitValues, null),
            }, Original, out reason);
            if (missing == 1)
            {
                Require(stack == null && reason.Contains("matches no call"), "another word is rejected: " + reason);
                continue;
            }
            Require(stack != null, "a word less " + missing + " is accepted: " + reason);
            StackFixture.Journal.Lines.Clear();
            stack.Run();
            Expect(new[] { "woke 4", "named Monday" }, "the frame continues after its call");
        }
    }

    private static void RejectsUnsupportedFrames()
    {
        var wait = typeof(StackFixture.Walker).GetMethod("Wait");
        var guarded = typeof(StackFixture.Walker).GetMethod("Guarded");
        var values = Locals(wait, 1, new Dictionary<Type, object> { { typeof(int), 1 } });
        values[0] = 1L;
        string reason;

        var wrongWord = new[] { new SavedTaskFrame(wait, WordAfter(wait, "Sleep") + 1, null, values, null) };
        Require(SavedTaskStack.Create(wrongWord, Original, out reason) == null && reason.Contains("matches no call"),
            "a word between calls is rejected: " + reason);

        var shortValues = new[] { new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, new object[] { 1L }, null) };
        Require(SavedTaskStack.Create(shortValues, Original, out reason) == null && reason.Contains("values"),
            "missing locals are rejected: " + reason);

        var wrongType = (object[])values.Clone();
        wrongType[1] = "text";
        var badType = new[] { new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, wrongType, null) };
        Require(SavedTaskStack.Create(badType, Original, out reason) == null && reason.Contains("cannot hold"),
            "a value of another type is rejected: " + reason);

        var inHandler = new[]
        {
            new SavedTaskFrame(guarded, WordAfter(guarded, "Wait"), null, Locals(guarded, 0, new Dictionary<Type, object>()), null),
            new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, values, null),
        };
        Require(SavedTaskStack.Create(inHandler, Original, out reason) == null && reason.Contains("handler"),
            "a call inside a handler is rejected: " + reason);

        var extraEvaluation = new[] { new SavedTaskFrame(wait, WordAfter(wait, "Sleep"), null, values, new object[] { 1 }) };
        Require(SavedTaskStack.Create(extraEvaluation, Original, out reason) == null && reason.Contains("evaluation"),
            "an evaluation stack of another depth is rejected: " + reason);
    }

    private static void ReadsEachBodyOnce()
    {
        const BindingFlags Hidden = BindingFlags.Static | BindingFlags.NonPublic;
        var plan = typeof(SavedTaskStack).GetNestedType("Plan", BindingFlags.NonPublic);
        var methods = new[] { typeof(StackFixture.Walker), typeof(StackFixture.Runner) }
            .SelectMany(type => type.GetMethods(BindingFlags.Instance | BindingFlags.Static
                | BindingFlags.Public | BindingFlags.DeclaredOnly)).ToArray();
        foreach (var method in methods)
        {
            var arguments = new object[] { method.GetMethodBody().GetILAsByteArray(), 0, method };
            var first = plan.GetMethod("Read", Hidden).Invoke(null, arguments);
            Require(ReferenceEquals(plan.GetMethod("Read", Hidden).Invoke(null, arguments), first),
                "the body of " + method.Name + " is read once");
            var offsets = ((System.Collections.IEnumerable)first).Cast<object>()
                .Select(op => (int)op.GetType().GetField("Offset", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(op));
            Require(offsets.SequenceEqual(Original(method).Body.Instructions.Select(instruction => instruction.Offset)),
                "the kept instructions of " + method.Name + " are its own");
        }
    }

    private static MethodDefinition Original(MethodBase method)
    {
        return (MethodDefinition)module.LookupToken(method.MetadataToken);
    }

    private static uint WordAfter(MethodBase method, string callee)
    {
        var definition = Original(method);
        var layout = MintLayout.Build(definition);
        foreach (var instruction in definition.Body.Instructions)
        {
            var target = instruction.Operand as MethodReference;
            int word;
            if (target != null && target.Name == callee && layout.TryGetReturn(instruction, out word))
                return (uint)word;
        }
        throw new InvalidOperationException("no call to " + callee);
    }

    private static object[] Locals(MethodBase method, int parameters, Dictionary<Type, object> byType)
    {
        var locals = method.GetMethodBody().LocalVariables;
        var values = new object[parameters + locals.Count];
        foreach (var local in locals)
        {
            object value;
            var type = local.LocalType.IsGenericParameter
                ? method.DeclaringType.GetGenericArguments()[local.LocalType.GenericParameterPosition] : local.LocalType;
            if (byType.TryGetValue(type, out value))
                values[parameters + local.LocalIndex] = value;
        }
        return values;
    }

    private static int Slot(MethodBase method, int parameters, Type type)
    {
        return parameters + method.GetMethodBody().LocalVariables.Single(local => local.LocalType == type).LocalIndex;
    }

    private static void Expect(string[] expected, string rule)
    {
        var actual = StackFixture.Journal.Lines;
        Require(actual.SequenceEqual(expected), rule + " (got: " + string.Join(", ", actual.ToArray()) + ")");
    }

    private static void Require(bool condition, string rule)
    {
        if (!condition)
            throw new InvalidOperationException(rule);
    }
}
