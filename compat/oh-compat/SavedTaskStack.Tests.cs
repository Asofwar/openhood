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
        RejectsUnsupportedFrames();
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
