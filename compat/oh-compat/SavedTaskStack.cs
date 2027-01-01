using System;
using System.Collections.Generic;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using System.Reflection.Emit;
using CecilInstruction = Mono.Cecil.Cil.Instruction;
using CecilMethod = Mono.Cecil.MethodDefinition;

namespace OpenHood.Compat
{
    /// <summary>A saved value that addresses a parameter or local of an earlier frame of the same stack.</summary>
    public sealed class SavedTaskReference
    {
        public readonly int Frame;
        public readonly int Field;

        public SavedTaskReference(int frame, int field)
        {
            Frame = frame;
            Field = field;
        }

        internal bool SameSlot(SavedTaskReference other)
        {
            return other != null && other.Frame == Frame && other.Field == Field;
        }
    }

    /// <summary>One frame of a saved task stack, ordered from the task entry to the suspended leaf.</summary>
    public sealed class SavedTaskFrame
    {
        public readonly MethodBase Method;
        public readonly uint Word;
        public readonly object This;
        public readonly object[] Values;
        public readonly object[] Evaluation;
        internal object Template;

        /// <param name="word">Saved translated word: after the pending call, or after the leaf sleep.</param>
        /// <param name="values">Parameters without <c>this</c>, then locals.</param>
        /// <param name="evaluation">Evaluation stack items below the arguments of the pending call.</param>
        public SavedTaskFrame(MethodBase method, uint word, object thisObject, object[] values, object[] evaluation)
        {
            Method = method;
            Word = word;
            This = thisObject;
            Values = values ?? new object[0];
            Evaluation = evaluation ?? new object[0];
        }
    }

    /// <summary>
    /// Continues a saved task stack. Each frame runs in a copy of its method made from the loaded
    /// CIL. The copy restores the saved locals and enters the protected regions around the pending
    /// call, then repeats only that call into the copy of the next frame. The leaf continues after
    /// its sleep. All other code, including the code after each return, is the original CIL.
    /// </summary>
    public sealed class SavedTaskStack
    {
        private readonly SavedTaskFrame[] frames;
        private Action<SavedTaskStack> entry;

        private SavedTaskStack(SavedTaskFrame[] frames)
        {
            this.frames = frames;
        }

        /// <summary>Number of frames.</summary>
        public int Count { get { return frames.Length; } }

        internal SavedTaskFrame[] Frames { get { return frames; } }

        public object Value(int frame, int slot) { return frames[frame].Values[slot]; }
        public object Evaluation(int frame, int index) { return frames[frame].Evaluation[index]; }
        public object This(int frame) { return frames[frame].This; }

        /// <summary>Runs the stack on the current thread until the entry frame returns.</summary>
        public void Run()
        {
            var run = entry;
            if (run == null)
                throw new InvalidOperationException("A saved task stack runs once.");
            entry = null;
            TaskFrameCapture.Continue(this, run);
        }

        /// <summary>
        /// Checks every frame and builds the copies. <paramref name="original"/> supplies the
        /// unmodified definition used to locate saved words. Returns null with a reason on rejection.
        /// </summary>
        public static SavedTaskStack Create(IList<SavedTaskFrame> frames, Func<MethodBase, CecilMethod> original,
            out string reason)
        {
            reason = null;
            if (frames == null || frames.Count == 0)
            {
                reason = "empty stack";
                return null;
            }
            var stack = new SavedTaskStack(frames.ToArray());
            try
            {
                var plans = Analyze(stack.frames, original);
                for (int index = plans.Length - 1; index >= 0; --index)
                    plans[index].Build(plans);
                stack.entry = BuildEntry(stack.frames[0], plans[0]);
                return stack;
            }
            catch (Rejected rejected)
            {
                reason = rejected.Message;
                return null;
            }
        }

        private static Plan[] Analyze(SavedTaskFrame[] frames, Func<MethodBase, CecilMethod> original)
        {
            var plans = new Plan[frames.Length];
            for (int index = 0; index < plans.Length; ++index)
                plans[index] = Plan.Analyze(frames, index, original);
            for (int index = 0; index < plans.Length; ++index)
                plans[index].CheckTransfers(plans);
            return plans;
        }

        internal static bool CanResume(SavedTaskFrame[] frames, out string reason)
        {
            reason = null;
            try
            {
                Analyze(frames, SavedTaskLayout.Find);
                for (int index = 0; index < frames.Length; ++index)
                {
                    var method = frames[index].Method;
                    uint checksum;
                    // The file names a method by its handle, and the receiver tells the instantiation.
                    if (method.IsStatic && method.DeclaringType.IsGenericType)
                        throw Reject(index, method, "a static method of a generic type");
                    if (SavedTaskLayout.IsDelegateInvoke(method) && !SavedTaskLayout.TryDelegateChecksum(method, out checksum))
                        throw Reject(index, method, "a delegate with " + method.GetParameters().Length + " parameters");
                }
                return true;
            }
            catch (Rejected rejected)
            {
                reason = rejected.Message;
                return false;
            }
        }

        private static Action<SavedTaskStack> BuildEntry(SavedTaskFrame root, Plan plan)
        {
            var method = new DynamicMethod("resume", typeof(void), new[] { typeof(SavedTaskStack) },
                typeof(SavedTaskStack), true);
            var il = method.GetILGenerator();
            var emitter = new ValueEmitter(il, 0);
            if (plan.HasThis)
                emitter.PushThis(root.This, plan.Owner, 0);
            for (int index = 0; index < plan.Parameters.Length; ++index)
                emitter.Push(root.Values[index], plan.Parameters[index], 0, index);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Call, plan.Clone);
            if (plan.Return != typeof(void))
                il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);
            return (Action<SavedTaskStack>)method.CreateDelegate(typeof(Action<SavedTaskStack>));
        }

        private sealed class Rejected : Exception
        {
            internal Rejected(string message) : base(message) { }
        }

        private static Rejected Reject(int frame, MethodBase method, string message)
        {
            string name = method == null || method.DeclaringType == null ? "?"
                : method.DeclaringType.FullName + "." + method.Name;
            return new Rejected("frame " + frame + " " + name + ": " + message);
        }

        private struct Op
        {
            internal int Offset;
            internal int Next;
            internal OpCode Code;
            internal int Operand;
        }

        private sealed class Block
        {
            internal int TryStart;
            internal int TryEnd;
            internal int End;
            internal readonly List<ExceptionHandlingClause> Handlers = new List<ExceptionHandlingClause>();

            internal bool Protects(int offset) { return offset >= TryStart && offset < TryEnd; }
            internal bool Handles(int offset) { return offset >= TryEnd && offset < End; }
        }

        private sealed class Plan
        {
            // The instructions of each body that was read, never changed after that.
            private static readonly Dictionary<MethodBase, List<Op>> known = new Dictionary<MethodBase, List<Op>>();

            internal SavedTaskFrame Frame;
            internal int Index;
            internal MethodInfo Method;
            internal Type Owner;
            internal bool HasThis;
            internal Type Return;
            internal Type[] Parameters;
            internal Type[] Locals;
            internal bool[] Pinned;
            internal Type[] TypeArguments;
            internal Type[] MethodArguments;
            internal byte[] Il;
            internal List<Op> Ops;
            internal List<Block> Blocks;
            internal Op Site;
            internal bool Leaf;
            internal bool Delegate;
            internal Type SleepFacade;
            internal int CaptureSite;
            internal DynamicMethod Clone;

            internal int ChainArgument { get { return Parameters.Length + (HasThis ? 1 : 0); } }

            internal static Plan Analyze(SavedTaskFrame[] frames, int index, Func<MethodBase, CecilMethod> original)
            {
                var frame = frames[index];
                var method = frame.Method as MethodInfo;
                if (method == null)
                    throw Reject(index, frame.Method, "a constructor or missing method");
                if (method.IsGenericMethodDefinition || method.ContainsGenericParameters)
                    throw Reject(index, method, "an open generic method");
                if ((method.CallingConvention & CallingConventions.VarArgs) != 0)
                    throw Reject(index, method, "a variable argument method");
                bool invoke = SavedTaskLayout.IsDelegateInvoke(method);
                var body = invoke ? null : method.GetMethodBody();
                if (body == null && !invoke)
                    throw Reject(index, method, "no CIL body");

                var plan = new Plan { Frame = frame, Index = index, Method = method };
                plan.Owner = method.DeclaringType;
                plan.HasThis = !method.IsStatic;
                if (plan.HasThis && (plan.Owner == null || plan.Owner.IsValueType))
                    throw Reject(index, method, "an instance method of a value type");
                if (plan.HasThis && (frame.This == null || !plan.Owner.IsInstanceOfType(frame.This)))
                    throw Reject(index, method, "the saved receiver does not match");
                plan.TypeArguments = plan.Owner != null && plan.Owner.IsGenericType ? plan.Owner.GetGenericArguments() : null;
                plan.MethodArguments = method.IsGenericMethod ? method.GetGenericArguments() : null;
                plan.Return = plan.Bind(method.ReturnType);
                plan.Parameters = method.GetParameters().Select(parameter => plan.Bind(parameter.ParameterType)).ToArray();
                if (invoke)
                {
                    plan.Locals = SavedTaskLayout.DelegateLocals();
                    plan.Pinned = new bool[plan.Locals.Length];
                }
                else
                {
                    var locals = body.LocalVariables.OrderBy(local => local.LocalIndex)
                        .Where(local => local.LocalType != typeof(CaptureDepth)).ToList();
                    plan.Locals = locals.Select(local => plan.Bind(local.LocalType)).ToArray();
                    plan.Pinned = locals.Select(local => local.IsPinned).ToArray();
                }
                if (frame.Values.Length != plan.Parameters.Length + plan.Locals.Length)
                    throw Reject(index, method, "saved " + frame.Values.Length + " values for "
                        + plan.Parameters.Length + " parameters and " + plan.Locals.Length + " locals");

                if (invoke)
                {
                    plan.AnalyzeDelegate(frames);
                    return plan;
                }

                plan.Il = body.GetILAsByteArray();
                plan.Ops = Read(plan.Il, index, method);
                plan.Blocks = Group(body.ExceptionHandlingClauses, index, method);

                // The saved word belongs to the unmodified translation of this body.
                var definition = original(method);
                if (definition == null || !definition.HasBody)
                    throw Reject(index, method, "the original definition is unavailable");
                var instructions = definition.Body.Instructions;
                var loaded = TaskFrameCapture.Map(definition);
                if (instructions.Count != (loaded == null ? plan.Ops.Count : loaded.Length))
                    throw Reject(index, method, "the loaded body differs from the original");
                for (int at = 0; at < instructions.Count; ++at)
                {
                    int mapped = loaded == null ? at : loaded[at];
                    if (mapped >= plan.Ops.Count)
                        throw Reject(index, method, "the loaded body misses a mapped instruction");
                    var current = plan.Ops[mapped];
                    var expected = instructions[at].OpCode;
                    bool widened = loaded != null && current.Code.OperandType == OperandType.InlineBrTarget
                        && expected.Name == current.Code.Name + ".s";
                    if ((loaded == null && instructions[at].Offset != current.Offset)
                        || (!widened && expected.Value != current.Code.Value))
                        throw Reject(index, method, "the loaded body differs from the original at IL_"
                            + plan.Ops[at].Offset.ToString("x4"));
                }
                MintLayout layout;
                try
                {
                    layout = MintLayout.Of(definition);
                }
                catch (NotSupportedException error)
                {
                    throw Reject(index, method, error.Message);
                }
                CecilInstruction site = null;
                foreach (var instruction in instructions)
                {
                    int word;
                    if (layout.TryGetReturn(instruction, out word) && word == frame.Word)
                    {
                        if (site != null)
                            throw Reject(index, method, "word " + frame.Word + " matches two calls");
                        site = instruction;
                    }
                }
                Rejected refusal;
                try
                {
                    if (site == null)
                        throw Reject(index, method, "word " + frame.Word + " matches no call");
                    plan.Settle(frames, definition, loaded, layout, site);
                    return plan;
                }
                catch (Rejected rejected)
                {
                    refusal = rejected;
                }
                // Saves of earlier versions can hold a smaller word. It counts only if a single
                // call fits the whole frame.
                CecilInstruction earlier = null;
                foreach (var instruction in instructions)
                {
                    if (!layout.WasReturn(instruction, frame.Word))
                        continue;
                    try
                    {
                        plan.Settle(frames, definition, loaded, layout, instruction);
                    }
                    catch (Rejected)
                    {
                        continue;
                    }
                    if (earlier != null)
                        throw refusal;
                    earlier = instruction;
                }
                if (earlier == null)
                    throw refusal;
                plan.Settle(frames, definition, loaded, layout, earlier);
                return plan;
            }

            // Takes a call as the position of the frame, or rejects it.
            private void Settle(SavedTaskFrame[] frames, CecilMethod definition, int[] loaded, MintLayout layout,
                CecilInstruction site)
            {
                int ordinal = definition.Body.Instructions.IndexOf(site);
                Site = Ops[loaded == null ? ordinal : loaded[ordinal]];
                CaptureSite = TaskFrameCapture.Site(definition, ordinal);
                Leaf = Index == frames.Length - 1;

                foreach (var block in Blocks)
                    if (block.Handles(Site.Offset))
                        throw Reject(Index, Method, "the pending call is inside an exception handler");

                var target = ResolveCall(Site);
                int arguments = target.GetParameters().Length + (target.IsStatic ? 0 : 1);
                int depth;
                if (!layout.TryGetDepth(site, out depth) || depth - arguments != Frame.Evaluation.Length)
                    throw Reject(Index, Method, "the saved evaluation stack does not fit the pending call");
                if (Leaf)
                {
                    if (!IsSleep(target))
                        throw Reject(Index, Method, "the leaf does not wait in Simulator.Sleep");
                    SleepFacade = target.DeclaringType;
                }
                else
                {
                    var next = frames[Index + 1];
                    Type receiver = next.This == null ? null : next.This.GetType();
                    var dispatched = AssemblyRewriter.ResolveCilDispatch(target, receiver,
                        Site.Code.Value == OpCodes.Callvirt.Value);
                    if (dispatched == null || next.Method == null
                        || !dispatched.MethodHandle.Equals(next.Method.MethodHandle)
                        || dispatched.DeclaringType != next.Method.DeclaringType)
                        throw Reject(Index, Method, "the pending call does not reach the next frame: "
                            + Name(dispatched ?? target) + (receiver == null ? ", no object" : ", object " + receiver.FullName)
                            + ", next " + Name(next.Method));
                }
            }

            // The runtime supplies this body, so the saved word has no CIL to match. The saved
            // locals identify the pending call instead: without a list the only target is called
            // once, and nothing but the return follows it.
            private void AnalyzeDelegate(SavedTaskFrame[] frames)
            {
                Delegate = true;
                if (Index == frames.Length - 1)
                    throw Reject(Index, Method, "a delegate call cannot be the leaf");
                if (Frame.Evaluation.Length != 0)
                    throw Reject(Index, Method, "the saved evaluation stack does not fit the pending call");
                var handler = (System.Delegate)Frame.This;
                int locals = Parameters.Length;
                if (Frame.Values[locals + 3] != null || handler.GetInvocationList().Length != 1)
                    throw Reject(Index, Method, "a position inside a delegate list");
                var next = frames[Index + 1];
                if (!ReferenceEquals(Frame.Values[locals + 2], handler)
                    || !ReferenceEquals(Frame.Values[locals + 4], handler.Target)
                    || handler.Method.IsStatic != (handler.Target == null))
                    throw Reject(Index, Method, "the saved target does not match the delegate");
                if (next.Method == null || !handler.Method.MethodHandle.Equals(next.Method.MethodHandle)
                    || handler.Method.DeclaringType != next.Method.DeclaringType
                    || !ReferenceEquals(handler.Target, next.This))
                    throw Reject(Index, Method, "the delegate does not call the next frame");
            }

            private static string Name(MethodBase method)
            {
                return method == null ? "no method" : method.DeclaringType + "." + method.Name;
            }

            private static bool IsSleep(MethodBase method)
            {
                var info = method as MethodInfo;
                return info != null && info.IsStatic && info.Name == "Sleep" && info.ReturnType == typeof(void)
                    && info.DeclaringType != null && info.DeclaringType.FullName == "Sims3.SimIFace.Simulator"
                    && info.GetParameters().Length == 1 && info.GetParameters()[0].ParameterType == typeof(uint);
            }

            private MethodBase ResolveCall(Op op)
            {
                if (op.Code.Value != OpCodes.Call.Value && op.Code.Value != OpCodes.Callvirt.Value)
                    throw Reject(Index, Method, "the saved word is not after a call");
                return Method.Module.ResolveMethod(Token(op), TypeArguments, MethodArguments);
            }

            private int Token(Op op)
            {
                return BitConverter.ToInt32(Il, op.Operand);
            }

            internal Type Bind(Type type)
            {
                if (type.IsGenericParameter)
                {
                    var arguments = type.DeclaringMethod != null ? MethodArguments : TypeArguments;
                    if (arguments == null || type.GenericParameterPosition >= arguments.Length)
                        throw Reject(Index, Method, "an unbound generic parameter");
                    return arguments[type.GenericParameterPosition];
                }
                if (!type.ContainsGenericParameters)
                    return type;
                if (type.IsByRef)
                    return Bind(type.GetElementType()).MakeByRefType();
                if (type.IsPointer)
                    return Bind(type.GetElementType()).MakePointerType();
                if (type.IsArray)
                {
                    var element = Bind(type.GetElementType());
                    return type.GetArrayRank() == 1 && type == type.GetElementType().MakeArrayType()
                        ? element.MakeArrayType() : element.MakeArrayType(type.GetArrayRank());
                }
                if (type.IsGenericType)
                    return type.GetGenericTypeDefinition().MakeGenericType(
                        type.GetGenericArguments().Select(Bind).ToArray());
                return type;
            }

            private static List<Op> Read(byte[] il, int index, MethodBase method)
            {
                lock (known)
                {
                    List<Op> ops;
                    if (!known.TryGetValue(method, out ops))
                    {
                        ops = Parse(il, index, method);
                        known.Add(method, ops);
                    }
                    return ops;
                }
            }

            private static List<Op> Parse(byte[] il, int index, MethodBase method)
            {
                var ops = new List<Op>();
                for (int offset = 0; offset < il.Length;)
                {
                    int start = offset;
                    OpCode code;
                    int operand;
                    bool token;
                    if (!AssemblyRewriter.TryReadCilInstruction(il, ref offset, out code, out operand, out token))
                        throw Reject(index, method, "unreadable CIL at IL_" + start.ToString("x4"));
                    if (code.OperandType == OperandType.InlineSig || code.Value == OpCodes.Jmp.Value
                        || code.Value == OpCodes.Arglist.Value)
                        throw Reject(index, method, "unsupported " + code.Name);
                    ops.Add(new Op { Offset = start, Next = offset, Code = code, Operand = operand });
                }
                return ops;
            }

            private static List<Block> Group(IList<ExceptionHandlingClause> clauses, int index, MethodBase method)
            {
                var blocks = new List<Block>();
                foreach (var clause in clauses)
                {
                    if (clause.Flags == ExceptionHandlingClauseOptions.Filter)
                        throw Reject(index, method, "an exception filter");
                    var block = blocks.FirstOrDefault(item => item.TryStart == clause.TryOffset
                        && item.TryEnd == clause.TryOffset + clause.TryLength);
                    if (block == null)
                    {
                        block = new Block { TryStart = clause.TryOffset, TryEnd = clause.TryOffset + clause.TryLength };
                        blocks.Add(block);
                    }
                    block.Handlers.Add(clause);
                }
                foreach (var block in blocks)
                {
                    block.Handlers.Sort((left, right) => left.HandlerOffset.CompareTo(right.HandlerOffset));
                    int at = block.TryEnd;
                    foreach (var handler in block.Handlers)
                    {
                        if (handler.HandlerOffset != at)
                            throw Reject(index, method, "handlers that do not follow their protected block");
                        at = handler.HandlerOffset + handler.HandlerLength;
                    }
                    block.End = at;
                }
                return blocks;
            }

            internal void CheckTransfers(Plan[] plans)
            {
                for (int item = 0; item < Frame.Evaluation.Length; ++item)
                {
                    object value = Frame.Evaluation[item];
                    var reference = value as SavedTaskReference;
                    if (reference != null)
                        Address(reference);
                }
                for (int slot = 0; slot < Parameters.Length; ++slot)
                {
                    object value = Frame.Values[slot];
                    if (Parameters[slot].IsByRef)
                    {
                        if (Index == 0)
                            throw Reject(Index, Method, "the entry frame takes a reference");
                        var reference = value as SavedTaskReference;
                        if (reference == null)
                            throw Reject(Index, Method, "a reference parameter has no saved slot");
                        plans[Index - 1].Address(reference);
                    }
                    else
                    {
                        Check(value, Parameters[slot], "parameter " + slot);
                    }
                }
                for (int local = 0; local < Locals.Length; ++local)
                {
                    object value = Frame.Values[Parameters.Length + local];
                    if (Pinned[local] && value != null)
                        throw Reject(Index, Method, "a saved pinned local");
                    if (!Pinned[local])
                        Check(value, Locals[local], "local " + local);
                }
            }

            private void Check(object value, Type type, string slot)
            {
                if (!CanPush(value, type))
                    throw Reject(Index, Method, slot + " of type " + type.FullName + " cannot hold the saved "
                        + (value == null ? "null" : value.GetType().FullName));
            }

            internal static bool CanPush(object value, Type type)
            {
                if (type.IsByRef || type.IsPointer || value is SavedTaskReference)
                    return false;
                if (value == null)
                    return true;
                if (!type.IsValueType)
                    return type.IsInstanceOfType(value);
                Type actual = value.GetType();
                return actual == type || Nullable.GetUnderlyingType(type) == actual
                    || (type.IsEnum && Enum.GetUnderlyingType(type) == actual)
                    || (actual.IsEnum && Enum.GetUnderlyingType(actual) == type);
            }

            /// <summary>Selects how this frame loads the address of a saved slot.</summary>
            internal Action<ILGenerator> Address(SavedTaskReference reference)
            {
                if (reference.Frame == Index)
                {
                    int field = reference.Field;
                    if (field < 0 || field >= Parameters.Length + Locals.Length)
                        throw Reject(Index, Method, "a reference to a missing slot");
                    if (field < Parameters.Length)
                    {
                        if (Parameters[field].IsByRef)
                            throw Reject(Index, Method, "a reference to a reference parameter");
                        int argument = field + (HasThis ? 1 : 0);
                        return il => il.Emit(OpCodes.Ldarga, (short)argument);
                    }
                    int local = field - Parameters.Length;
                    return il => il.Emit(OpCodes.Ldloca, (short)local);
                }
                if (reference.Frame < Index)
                {
                    for (int slot = 0; slot < Parameters.Length; ++slot)
                    {
                        if (Parameters[slot].IsByRef && reference.SameSlot(Frame.Values[slot] as SavedTaskReference))
                        {
                            int argument = slot + (HasThis ? 1 : 0);
                            return il => il.Emit(OpCodes.Ldarg, (short)argument);
                        }
                    }
                }
                throw Reject(Index, Method, "a reference to a slot this frame cannot address");
            }

            internal void Build(Plan[] plans)
            {
                var types = new List<Type>();
                if (HasThis)
                    types.Add(Owner);
                types.AddRange(Parameters);
                types.Add(typeof(SavedTaskStack));
                Clone = new DynamicMethod("resume " + Method.Name, Return, types.ToArray(),
                    Owner ?? typeof(SavedTaskStack), true);
                var il = Clone.GetILGenerator();
                var copier = new Copier(this, plans, il);
                if (Delegate)
                    copier.EmitDelegate();
                else
                    copier.Emit();
                // Finish the method now so that the caller copy references a completed method.
                types.Add(Return);
                Clone.CreateDelegate(Expression.GetDelegateType(types.ToArray()));
            }
        }

        /// <summary>Loads saved values with the type expected by a slot.</summary>
        private sealed class ValueEmitter
        {
            private readonly ILGenerator il;
            private readonly int chain;

            internal ValueEmitter(ILGenerator il, int chain)
            {
                this.il = il;
                this.chain = chain;
            }

            private void Chain()
            {
                il.Emit(OpCodes.Ldarg, (short)chain);
            }

            internal void PushThis(object value, Type type, int frame)
            {
                Chain();
                il.Emit(OpCodes.Ldc_I4, frame);
                il.Emit(OpCodes.Call, typeof(SavedTaskStack).GetMethod("This"));
                il.Emit(OpCodes.Castclass, type);
            }

            internal void Push(object value, Type type, int frame, int slot)
            {
                if (value == null)
                {
                    PushDefault(type);
                    return;
                }
                Chain();
                il.Emit(OpCodes.Ldc_I4, frame);
                il.Emit(OpCodes.Ldc_I4, slot);
                il.Emit(OpCodes.Call, typeof(SavedTaskStack).GetMethod("Value"));
                Convert(type);
            }

            internal void PushEvaluation(object value, int frame, int index)
            {
                if (value == null)
                {
                    il.Emit(OpCodes.Ldnull);
                    return;
                }
                Chain();
                il.Emit(OpCodes.Ldc_I4, frame);
                il.Emit(OpCodes.Ldc_I4, index);
                il.Emit(OpCodes.Call, typeof(SavedTaskStack).GetMethod("Evaluation"));
                Convert(value.GetType());
            }

            private void Convert(Type type)
            {
                if (type.IsValueType)
                    il.Emit(OpCodes.Unbox_Any, type);
                else if (type != typeof(object))
                    il.Emit(OpCodes.Castclass, type);
            }

            internal void PushDefault(Type type)
            {
                if (!type.IsValueType)
                {
                    il.Emit(OpCodes.Ldnull);
                    return;
                }
                var temporary = il.DeclareLocal(type);
                il.Emit(OpCodes.Ldloca, temporary);
                il.Emit(OpCodes.Initobj, type);
                il.Emit(OpCodes.Ldloc, temporary);
            }
        }

        /// <summary>Copies one loaded body and inserts its resume path.</summary>
        private sealed class Copier
        {
            private static readonly Dictionary<short, OpCode> longForms = LongForms();
            private readonly Plan plan;
            private readonly Plan[] plans;
            private readonly ILGenerator il;
            private readonly ValueEmitter values;
            private readonly Dictionary<int, Label> labels = new Dictionary<int, Label>();
            private readonly List<Block> path;
            private readonly Dictionary<Block, Label> entries = new Dictionary<Block, Label>();
            private LocalBuilder resuming;

            internal Copier(Plan plan, Plan[] plans, ILGenerator il)
            {
                this.plan = plan;
                this.plans = plans;
                this.il = il;
                values = new ValueEmitter(il, plan.ChainArgument);
                // Protected blocks around the pending call, outermost first.
                path = plan.Delegate ? null : plan.Blocks.Where(block => block.Protects(plan.Site.Offset))
                    .OrderBy(block => block.TryStart).ThenByDescending(block => block.End).ToList();
            }

            private static Dictionary<short, OpCode> LongForms()
            {
                var codes = typeof(OpCodes).GetFields(BindingFlags.Public | BindingFlags.Static)
                    .Select(field => (OpCode)field.GetValue(null)).ToList();
                var result = new Dictionary<short, OpCode>();
                foreach (var code in codes.Where(code => code.OperandType == OperandType.ShortInlineBrTarget))
                {
                    string name = code.Name.Substring(0, code.Name.Length - 2);
                    result[code.Value] = codes.Single(other => other.Name == name);
                }
                return result;
            }

            /// <summary>Repeats the only call of a delegate and returns its result.</summary>
            internal void EmitDelegate()
            {
                EmitDepth();
                il.Emit(OpCodes.Ldarg, (short)plan.ChainArgument);
                il.Emit(OpCodes.Ldc_I4, plan.Index);
                il.Emit(OpCodes.Ldc_I4, TaskFrameCapture.RestoredInvoke);
                il.Emit(OpCodes.Ldnull);
                il.Emit(OpCodes.Call, typeof(TaskFrameCapture).GetMethod("EnterRestored"));
                EmitNextCall();
                il.Emit(OpCodes.Ldloc_0);
                il.Emit(OpCodes.Call, typeof(TaskFrameCapture).GetMethod("Leave"));
                il.Emit(OpCodes.Pop);
                il.Emit(OpCodes.Ret);
            }

            // Take the depth where the captured method does, before its first pending call.
            private void EmitDepth()
            {
                var depth = il.DeclareLocal(typeof(CaptureDepth));
                il.Emit(OpCodes.Call, typeof(TaskFrameCapture).GetMethod("Depth"));
                il.Emit(OpCodes.Stloc, depth);
            }

            private Label LabelAt(int offset)
            {
                Label label;
                if (!labels.TryGetValue(offset, out label))
                {
                    label = il.DefineLabel();
                    labels.Add(offset, label);
                }
                return label;
            }

            internal void Emit()
            {
                for (int local = 0; local < plan.Locals.Length; ++local)
                    il.DeclareLocal(plan.Locals[local], plan.Pinned[local]);
                EmitDepth();
                // The marks of the finally blocks keep their places behind the depth.
                int marks = plan.Method.GetMethodBody().LocalVariables.Count(local => local.LocalType == typeof(CaptureDepth));
                for (int mark = 1; mark < marks; ++mark)
                    il.DeclareLocal(typeof(CaptureDepth));
                resuming = il.DeclareLocal(typeof(bool));
                foreach (var block in path)
                    entries[block] = il.DefineLabel();
                CollectTargets();

                // Prologue outside every protected block.
                for (int local = 0; local < plan.Locals.Length; ++local)
                {
                    object value = plan.Frame.Values[plan.Parameters.Length + local];
                    if (value == null || plan.Pinned[local])
                        continue;
                    values.Push(value, plan.Locals[local], plan.Index, plan.Parameters.Length + local);
                    il.Emit(OpCodes.Stloc, (short)local);
                }
                il.Emit(OpCodes.Ldc_I4_1);
                il.Emit(OpCodes.Stloc, resuming);
                if (path.Count == 0)
                    EmitResume();
                else
                    il.Emit(OpCodes.Br, entries[path[0]]);

                foreach (var op in plan.Ops)
                {
                    EnterOffset(op.Offset);
                    Copy(op);
                }
                EnterOffset(plan.Il.Length);
            }

            private void CollectTargets()
            {
                foreach (var op in plan.Ops)
                {
                    switch (op.Code.OperandType)
                    {
                        case OperandType.ShortInlineBrTarget:
                            LabelAt(op.Next + (sbyte)plan.Il[op.Operand]);
                            break;
                        case OperandType.InlineBrTarget:
                            LabelAt(op.Next + BitConverter.ToInt32(plan.Il, op.Operand));
                            break;
                        case OperandType.InlineSwitch:
                            int count = BitConverter.ToInt32(plan.Il, op.Operand);
                            for (int item = 0; item < count; ++item)
                                LabelAt(op.Next + BitConverter.ToInt32(plan.Il, op.Operand + 4 + 4 * item));
                            break;
                    }
                }
                LabelAt(plan.Site.Next);
            }

            private void EnterOffset(int offset)
            {
                // Blocks that end here close innermost first.
                foreach (var block in plan.Blocks.Where(block => block.End == offset)
                    .OrderByDescending(block => block.TryStart))
                    il.EndExceptionBlock();
                foreach (var block in plan.Blocks)
                {
                    foreach (var handler in block.Handlers.Where(handler => handler.HandlerOffset == offset))
                    {
                        if (handler.Flags == ExceptionHandlingClauseOptions.Finally)
                            il.BeginFinallyBlock();
                        else if (handler.Flags == ExceptionHandlingClauseOptions.Fault)
                            il.BeginFaultBlock();
                        else
                            il.BeginCatchBlock(plan.Bind(handler.CatchType));
                    }
                }
                bool marked = false;
                foreach (var block in plan.Blocks.Where(block => block.TryStart == offset)
                    .OrderByDescending(block => block.End))
                {
                    il.BeginExceptionBlock();
                    if (!marked)
                    {
                        MarkOriginal(offset);
                        marked = true;
                    }
                    Label entry;
                    if (entries.TryGetValue(block, out entry))
                    {
                        il.MarkLabel(entry);
                        EmitDispatch(block);
                    }
                }
                if (!marked)
                    MarkOriginal(offset);
            }

            private void MarkOriginal(int offset)
            {
                Label label;
                if (labels.TryGetValue(offset, out label))
                    il.MarkLabel(label);
            }

            private void EmitDispatch(Block block)
            {
                int at = path.IndexOf(block);
                if (at + 1 < path.Count)
                {
                    il.Emit(OpCodes.Ldloc, resuming);
                    il.Emit(OpCodes.Brtrue, entries[path[at + 1]]);
                    return;
                }
                var skip = il.DefineLabel();
                il.Emit(OpCodes.Ldloc, resuming);
                il.Emit(OpCodes.Brfalse, skip);
                EmitResume();
                il.MarkLabel(skip);
            }

            /// <summary>Restores the evaluation stack and repeats the pending call, or continues after the sleep.</summary>
            private void EmitResume()
            {
                il.Emit(OpCodes.Ldc_I4_0);
                il.Emit(OpCodes.Stloc, resuming);
                if (plan.CaptureSite != 0)
                {
                    il.Emit(OpCodes.Ldarg, (short)plan.ChainArgument);
                    il.Emit(OpCodes.Ldc_I4, plan.Index);
                    il.Emit(OpCodes.Ldc_I4, plan.CaptureSite);
                    EmitSlotAddresses();
                    il.Emit(OpCodes.Call, typeof(TaskFrameCapture).GetMethod("EnterRestored"));
                }
                var frame = plan.Frame;
                for (int item = 0; item < frame.Evaluation.Length; ++item)
                {
                    var reference = frame.Evaluation[item] as SavedTaskReference;
                    if (reference != null)
                        plan.Address(reference)(il);
                    else
                        values.PushEvaluation(frame.Evaluation[item], plan.Index, item);
                }
                if (plan.Leaf)
                {
                    // Deliver removal inside the original protected region,
                    // before any instruction following the saved sleep.
                    il.Emit(OpCodes.Ldtoken, plan.SleepFacade);
                    il.Emit(OpCodes.Call, typeof(ManagedTaskBridge).GetMethod("InterruptRemovedSleep"));
                }
                else
                    EmitNextCall();
                il.Emit(OpCodes.Br, labels[plan.Site.Next]);
            }

            private void EmitNextCall()
            {
                var next = plans[plan.Index + 1];
                if (next.HasThis)
                    values.PushThis(next.Frame.This, next.Owner, next.Index);
                for (int slot = 0; slot < next.Parameters.Length; ++slot)
                {
                    if (next.Parameters[slot].IsByRef)
                        plan.Address((SavedTaskReference)next.Frame.Values[slot])(il);
                    else
                        values.Push(next.Frame.Values[slot], next.Parameters[slot], next.Index, slot);
                }
                il.Emit(OpCodes.Ldarg, (short)plan.ChainArgument);
                il.Emit(OpCodes.Call, next.Clone);
            }

            private void EmitSlotAddresses()
            {
                if (!plan.Parameters.Any(type => type.IsByRef)
                    && (plan.Leaf || !plans[plan.Index + 1].Parameters.Any(type => type.IsByRef)))
                {
                    il.Emit(OpCodes.Ldnull);
                    return;
                }
                int count = plan.Parameters.Length + plan.Locals.Length;
                il.Emit(OpCodes.Ldc_I4, count);
                il.Emit(OpCodes.Newarr, typeof(IntPtr));
                for (int slot = 0; slot < count; ++slot)
                {
                    il.Emit(OpCodes.Dup);
                    il.Emit(OpCodes.Ldc_I4, slot);
                    if (slot < plan.Parameters.Length)
                        il.Emit(plan.Parameters[slot].IsByRef ? OpCodes.Ldarg : OpCodes.Ldarga,
                            (short)(slot + (plan.HasThis ? 1 : 0)));
                    else
                        il.Emit(OpCodes.Ldloca, (short)(slot - plan.Parameters.Length));
                    il.Emit(OpCodes.Conv_I);
                    il.Emit(OpCodes.Stelem_I);
                }
            }

            private void Copy(Op op)
            {
                var code = op.Code;
                byte[] bytes = plan.Il;
                int at = op.Operand;
                var module = plan.Method.Module;
                switch (code.OperandType)
                {
                    case OperandType.InlineNone:
                        il.Emit(code);
                        break;
                    case OperandType.ShortInlineBrTarget:
                        il.Emit(longForms[code.Value], labels[op.Next + (sbyte)bytes[at]]);
                        break;
                    case OperandType.InlineBrTarget:
                        il.Emit(code, labels[op.Next + BitConverter.ToInt32(bytes, at)]);
                        break;
                    case OperandType.InlineSwitch:
                        int count = BitConverter.ToInt32(bytes, at);
                        var targets = new Label[count];
                        for (int item = 0; item < count; ++item)
                            targets[item] = labels[op.Next + BitConverter.ToInt32(bytes, at + 4 + 4 * item)];
                        il.Emit(code, targets);
                        break;
                    case OperandType.ShortInlineI:
                    case OperandType.ShortInlineVar:
                        il.Emit(code, bytes[at]);
                        break;
                    case OperandType.InlineVar:
                        il.Emit(code, BitConverter.ToInt16(bytes, at));
                        break;
                    case OperandType.InlineI:
                        il.Emit(code, BitConverter.ToInt32(bytes, at));
                        break;
                    case OperandType.InlineI8:
                        il.Emit(code, BitConverter.ToInt64(bytes, at));
                        break;
                    case OperandType.ShortInlineR:
                        il.Emit(code, BitConverter.ToSingle(bytes, at));
                        break;
                    case OperandType.InlineR:
                        il.Emit(code, BitConverter.ToDouble(bytes, at));
                        break;
                    case OperandType.InlineString:
                        il.Emit(code, module.ResolveString(BitConverter.ToInt32(bytes, at)));
                        break;
                    case OperandType.InlineField:
                        il.Emit(code, module.ResolveField(BitConverter.ToInt32(bytes, at),
                            plan.TypeArguments, plan.MethodArguments));
                        break;
                    case OperandType.InlineType:
                        il.Emit(code, module.ResolveType(BitConverter.ToInt32(bytes, at),
                            plan.TypeArguments, plan.MethodArguments));
                        break;
                    case OperandType.InlineMethod:
                        EmitMember(code, module.ResolveMethod(BitConverter.ToInt32(bytes, at),
                            plan.TypeArguments, plan.MethodArguments));
                        break;
                    case OperandType.InlineTok:
                        EmitMember(code, module.ResolveMember(BitConverter.ToInt32(bytes, at),
                            plan.TypeArguments, plan.MethodArguments));
                        break;
                    default:
                        throw Reject(plan.Index, plan.Method, "unsupported operand of " + code.Name);
                }
            }

            private void EmitMember(OpCode code, MemberInfo member)
            {
                var type = member as Type;
                var field = member as FieldInfo;
                var constructor = member as ConstructorInfo;
                var method = member as MethodInfo;
                if (type != null)
                    il.Emit(code, type);
                else if (field != null)
                    il.Emit(code, field);
                else if (constructor != null)
                    il.Emit(code, constructor);
                else if (method != null)
                    il.Emit(code, method);
                else
                    throw Reject(plan.Index, plan.Method, "an unresolved member");
            }
        }
    }
}
