using System;
using System.Collections.Generic;
using System.Linq;
using Mono.Cecil;
using Mono.Cecil.Cil;
using Mono.Collections.Generic;

namespace OpenHood.Compat
{
    /// <summary>
    /// Predicts the 16-bit word positions that the Steam 1.67.2 managed-code
    /// translator assigns to the CIL instructions of one method.
    /// </summary>
    public sealed class MintLayout
    {
        private enum Kind { I4, I8, R8, O, MP, VT }

        private struct Slot
        {
            internal readonly Kind Kind;
            internal Slot(Kind kind) { Kind = kind; }
        }

        // Guards `known`. A build below it takes the lock of SavedTaskLayout, never the reverse.
        private static readonly object sync = new object();
        private static readonly Dictionary<MethodDefinition, MintLayout> known =
            new Dictionary<MethodDefinition, MintLayout>();

        private readonly MethodDefinition method;
        private readonly Dictionary<int, int> starts = new Dictionary<int, int>();
        private readonly Dictionary<int, int> operations = new Dictionary<int, int>();
        private readonly Dictionary<int, int> returns = new Dictionary<int, int>();
        private readonly Dictionary<int, int> depths = new Dictionary<int, int>();
        private readonly HashSet<int> blockStarts = new HashSet<int>();
        private readonly Dictionary<int, Slot[]> entryStacks = new Dictionary<int, Slot[]>();
        private readonly List<Slot> stack = new List<Slot>();
        // Boxes of value types that another assembly defines, by offset.
        private readonly List<KeyValuePair<int, string>> foreignBoxes = new List<KeyValuePair<int, string>>();
        private readonly List<string> approximations = new List<string>();
        private int words;
        private int lastStart = -1;
        private int lastStoreLocal = -1;
        private bool lastStoreNarrowable;

        private MintLayout(MethodDefinition method)
        {
            this.method = method;
        }

        /// <summary>The number of words in the translated body.</summary>
        public int Length { get { return words; } }

        /// <summary>Constructs that the model could only estimate, in instruction order.</summary>
        public IList<string> Approximations { get { return approximations; } }

        /// <summary>
        /// Gets the layout of a method with a CIL body, built at the first request. A save asks for
        /// the same few methods once per frame of every task.
        /// </summary>
        public static MintLayout Of(MethodDefinition method)
        {
            if (method == null)
                return Build(method);
            lock (sync)
            {
                MintLayout layout;
                if (!known.TryGetValue(method, out layout))
                {
                    layout = Build(method);
                    known.Add(method, layout);
                }
                return layout;
            }
        }

        /// <summary>
        /// Drops the kept layouts. One built before an image was registered may have treated a
        /// method of that image as unresolved.
        /// </summary>
        internal static void Forget()
        {
            lock (sync)
                known.Clear();
        }

        /// <summary>Builds the layout of a method with a CIL body.</summary>
        public static MintLayout Build(MethodDefinition method)
        {
            if (method == null || !method.HasBody)
                throw new ArgumentException("The method has no CIL body.");
            var layout = new MintLayout(method);
            layout.Translate();
            return layout;
        }

        /// <summary>Gets the first word emitted for an instruction.</summary>
        public int StartOf(Instruction instruction)
        {
            return starts[instruction.Offset];
        }

        /// <summary>Gets the word holding the operation of a call, or the first word of an inlined body.</summary>
        public int OperationOf(Instruction instruction)
        {
            int word;
            return operations.TryGetValue(instruction.Offset, out word) ? word : starts[instruction.Offset];
        }

        /// <summary>
        /// Gets the word at which a call that was not inlined resumes its caller. A value-type
        /// result or argument cleanup that follows the call is not part of the call itself.
        /// </summary>
        public bool TryGetReturn(Instruction instruction, out int word)
        {
            return returns.TryGetValue(instruction.Offset, out word);
        }

        /// <summary>
        /// Tells whether an earlier version of this model could have saved the word for a call. It
        /// gave a box of a foreign value type no words until a signature had named the type.
        /// </summary>
        public bool WasReturn(Instruction instruction, long word)
        {
            int current;
            if (!returns.TryGetValue(instruction.Offset, out current) || word >= current)
                return false;
            var missing = new HashSet<long> { 0 };
            foreach (var type in foreignBoxes.Where(box => box.Key < instruction.Offset).GroupBy(box => box.Value))
                missing.UnionWith(missing.Select(count => count + 2 * type.Count()).ToList());
            return missing.Contains(current - word);
        }

        /// <summary>Gets the number of evaluation stack items before a translated instruction.</summary>
        public bool TryGetDepth(Instruction instruction, out int depth)
        {
            return depths.TryGetValue(instruction.Offset, out depth);
        }

        /// <summary>Gets the first word after an instruction.</summary>
        public int EndOf(Instruction instruction)
        {
            return instruction.Next == null ? words : starts[instruction.Next.Offset];
        }

        private void Translate()
        {
            var body = method.Body;
            blockStarts.Add(0);
            foreach (var instruction in body.Instructions)
            {
                var target = instruction.Operand as Instruction;
                if (target != null)
                    blockStarts.Add(target.Offset);
                var targets = instruction.Operand as Instruction[];
                if (targets != null)
                    foreach (var item in targets)
                        blockStarts.Add(item.Offset);
            }
            foreach (var handler in body.ExceptionHandlers)
            {
                blockStarts.Add(handler.HandlerStart.Offset);
                entryStacks[handler.HandlerStart.Offset] = handler.HandlerType == ExceptionHandlerType.Catch
                    ? new[] { new Slot(Kind.O) } : new Slot[0];
            }

            // Each parameter is copied from the caller before the body.
            foreach (var parameter in method.Parameters)
                words += KindOf(parameter.ParameterType) == Kind.VT ? 4 : 2;

            bool generating = true;
            var instructions = body.Instructions;
            for (int index = 0; index < instructions.Count; ++index)
            {
                var instruction = instructions[index];
                int offset = instruction.Offset;
                starts[offset] = words;
                Slot[] entry;
                if (entryStacks.TryGetValue(offset, out entry))
                {
                    stack.Clear();
                    stack.AddRange(entry);
                }
                if (blockStarts.Contains(offset))
                    generating = true;
                if (!generating)
                    continue;

                depths[offset] = stack.Count;
                int before = words;
                int consumed = Emit(instructions, index, ref generating);
                for (int skipped = 1; skipped <= consumed; ++skipped)
                    starts[instructions[index + skipped].Offset] = words;
                if (words != before)
                {
                    lastStart = before;
                }
                else if (blockStarts.Contains(offset) && index + consumed + 1 < instructions.Count)
                {
                    blockStarts.Add(instructions[index + consumed + 1].Offset);
                }
                if (words != before && !IsStoreLocal(instruction.OpCode.Code))
                    lastStoreLocal = -1;
                index += consumed;
            }
        }

        private int Emit(Collection<Instruction> instructions, int index, ref bool generating)
        {
            var instruction = instructions[index];
            var next = index + 1 < instructions.Count ? instructions[index + 1] : null;
            switch (instruction.OpCode.Code)
            {
                case Code.Nop:
                case Code.Volatile:
                case Code.Tail:
                case Code.Unaligned:
                case Code.Readonly:
                case Code.Constrained:
                    return 0;
                case Code.Break:
                    words += 1;
                    return 0;

                case Code.Ldarg_0: case Code.Ldarg_1: case Code.Ldarg_2: case Code.Ldarg_3:
                case Code.Ldarg_S: case Code.Ldarg:
                    LoadArgument(ArgumentIndex(instruction));
                    return 0;
                case Code.Starg_S: case Code.Starg:
                    StoreArgument(ArgumentIndex(instruction));
                    return 0;
                case Code.Ldarga_S: case Code.Ldarga:
                    words += method.HasThis && ArgumentIndex(instruction) == 0 ? 1 : 2;
                    Push(Kind.MP);
                    return 0;
                case Code.Ldloc_0: case Code.Ldloc_1: case Code.Ldloc_2: case Code.Ldloc_3:
                case Code.Ldloc_S: case Code.Ldloc:
                    LoadLocal(LocalIndex(instruction), instruction);
                    return 0;
                case Code.Stloc_0: case Code.Stloc_1: case Code.Stloc_2: case Code.Stloc_3:
                case Code.Stloc_S: case Code.Stloc:
                    StoreLocal(LocalIndex(instruction));
                    return 0;
                case Code.Ldloca_S: case Code.Ldloca:
                    words += 2;
                    Push(Kind.MP);
                    return 0;

                case Code.Ldnull:
                    words += 1;
                    Push(Kind.O);
                    return 0;
                case Code.Ldc_I4_0:
                    if (next != null && next.OpCode.Code == Code.Ceq && !blockStarts.Contains(next.Offset)
                        && stack.Count > 0 && Top(0) == Kind.I4)
                    {
                        words += 1;
                        return 1;
                    }
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldc_I4_1:
                    if (next != null && (next.OpCode.Code == Code.Add || next.OpCode.Code == Code.Sub)
                        && !blockStarts.Contains(next.Offset) && stack.Count > 0 && Top(0) == Kind.I4)
                    {
                        words += 1;
                        return 1;
                    }
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldc_I4_M1: case Code.Ldc_I4_2: case Code.Ldc_I4_3: case Code.Ldc_I4_4:
                case Code.Ldc_I4_5: case Code.Ldc_I4_6: case Code.Ldc_I4_7: case Code.Ldc_I4_8:
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldc_I4_S:
                    words += 2;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldc_I4:
                    words += 3;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldc_I8:
                    words += 5;
                    Push(Kind.I8);
                    return 0;
                case Code.Ldc_R4:
                    words += 3;
                    Push(Kind.R8);
                    return 0;
                case Code.Ldc_R8:
                    words += 5;
                    Push(Kind.R8);
                    return 0;
                case Code.Ldstr:
                    words += 2;
                    Push(Kind.O);
                    return 0;

                case Code.Dup:
                {
                    Kind kind = Top(0);
                    words += kind == Kind.VT ? 3 : 1;
                    Push(kind);
                    return 0;
                }
                case Code.Pop:
                    words += Pop() == Kind.VT ? 5 : 1;
                    return 0;

                case Code.Call:
                case Code.Callvirt:
                    return Call(instructions, index);
                case Code.Calli:
                {
                    var site = (CallSite)instruction.Operand;
                    Pop();
                    PopMany(site.Parameters.Count + (site.HasThis ? 1 : 0));
                    words += 2;
                    if (HasValueParameter(site.Parameters, null) || IsValue(site.ReturnType))
                        words += 4;
                    PushResult(site.ReturnType);
                    return 0;
                }
                case Code.Newobj:
                {
                    var constructor = (MethodReference)instruction.Operand;
                    PopMany(constructor.Parameters.Count);
                    words += 2;
                    bool value = IsValue(constructor.DeclaringType);
                    if (value || HasValueParameter(constructor.Parameters, constructor))
                        words += 4;
                    Push(value ? Kind.VT : Kind.O);
                    return 0;
                }
                case Code.Jmp:
                    words += 2;
                    generating = false;
                    return 0;
                case Code.Ret:
                    if (method.ReturnType.MetadataType != MetadataType.Void)
                        Pop();
                    words += IsValue(method.ReturnType) ? 3 : 1;
                    generating = false;
                    return 0;

                case Code.Br: case Code.Br_S:
                case Code.Leave: case Code.Leave_S:
                    Branch(instruction);
                    generating = false;
                    return 0;
                case Code.Brfalse: case Code.Brfalse_S:
                case Code.Brtrue: case Code.Brtrue_S:
                    Pop();
                    Branch(instruction);
                    return 0;
                case Code.Beq: case Code.Beq_S: case Code.Bge: case Code.Bge_S:
                case Code.Bgt: case Code.Bgt_S: case Code.Ble: case Code.Ble_S:
                case Code.Blt: case Code.Blt_S: case Code.Bne_Un: case Code.Bne_Un_S:
                case Code.Bge_Un: case Code.Bge_Un_S: case Code.Bgt_Un: case Code.Bgt_Un_S:
                case Code.Ble_Un: case Code.Ble_Un_S: case Code.Blt_Un: case Code.Blt_Un_S:
                {
                    Kind right = Pop();
                    Kind left = Pop();
                    if ((right == Kind.I4 && left == Kind.I8) || (right == Kind.I8 && left == Kind.I4))
                        words += 1;
                    Branch(instruction);
                    return 0;
                }
                case Code.Switch:
                    Pop();
                    words += 3 + 2 * ((Instruction[])instruction.Operand).Length;
                    foreach (var target in (Instruction[])instruction.Operand)
                        Remember(target);
                    return 0;

                case Code.Ldind_I1: case Code.Ldind_U1: case Code.Ldind_I2: case Code.Ldind_U2:
                case Code.Ldind_I4: case Code.Ldind_U4: case Code.Ldind_I:
                    Pop();
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldind_I8:
                    Pop();
                    words += 1;
                    Push(Kind.I8);
                    return 0;
                case Code.Ldind_R4: case Code.Ldind_R8:
                    Pop();
                    words += 1;
                    Push(Kind.R8);
                    return 0;
                case Code.Ldind_Ref:
                    Pop();
                    words += 1;
                    Push(Kind.O);
                    return 0;
                case Code.Stind_Ref: case Code.Stind_I1: case Code.Stind_I2: case Code.Stind_I4:
                case Code.Stind_I8: case Code.Stind_R4: case Code.Stind_R8: case Code.Stind_I:
                    PopMany(2);
                    words += 1;
                    return 0;

                case Code.Add: case Code.Sub: case Code.Mul: case Code.Div: case Code.Div_Un:
                case Code.Rem: case Code.Rem_Un: case Code.And: case Code.Or: case Code.Xor:
                case Code.Shl: case Code.Shr: case Code.Shr_Un:
                case Code.Add_Ovf: case Code.Add_Ovf_Un: case Code.Mul_Ovf: case Code.Mul_Ovf_Un:
                case Code.Sub_Ovf: case Code.Sub_Ovf_Un:
                {
                    Pop();
                    Kind left = Pop();
                    words += 1;
                    Push(left == Kind.MP ? Kind.I4 : left);
                    return 0;
                }
                case Code.Neg: case Code.Not:
                    words += 1;
                    return 0;
                case Code.Ceq: case Code.Cgt: case Code.Cgt_Un: case Code.Clt: case Code.Clt_Un:
                    PopMany(2);
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ckfinite:
                    words += 1;
                    return 0;

                case Code.Conv_I1: case Code.Conv_U1: case Code.Conv_I2: case Code.Conv_U2:
                    Pop();
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Conv_I4: case Code.Conv_U4: case Code.Conv_I: case Code.Conv_U:
                {
                    Kind kind = Pop();
                    if (kind == Kind.I8 || kind == Kind.R8)
                        words += 1;
                    Push(Kind.I4);
                    return 0;
                }
                case Code.Conv_I8: case Code.Conv_U8:
                {
                    Kind kind = Pop();
                    if (kind != Kind.I8)
                        words += 1;
                    Push(Kind.I8);
                    return 0;
                }
                case Code.Conv_R4:
                    Pop();
                    words += 1;
                    Push(Kind.R8);
                    return 0;
                case Code.Conv_R8: case Code.Conv_R_Un:
                    if (Pop() != Kind.R8)
                        words += 1;
                    Push(Kind.R8);
                    return 0;
                case Code.Conv_Ovf_I8: case Code.Conv_Ovf_U8: case Code.Conv_Ovf_I8_Un: case Code.Conv_Ovf_U8_Un:
                    Pop();
                    words += 1;
                    Push(Kind.I8);
                    return 0;
                case Code.Conv_Ovf_I1: case Code.Conv_Ovf_U1: case Code.Conv_Ovf_I2: case Code.Conv_Ovf_U2:
                case Code.Conv_Ovf_I4: case Code.Conv_Ovf_U4: case Code.Conv_Ovf_I: case Code.Conv_Ovf_U:
                case Code.Conv_Ovf_I1_Un: case Code.Conv_Ovf_U1_Un: case Code.Conv_Ovf_I2_Un:
                case Code.Conv_Ovf_U2_Un: case Code.Conv_Ovf_I4_Un: case Code.Conv_Ovf_U4_Un:
                case Code.Conv_Ovf_I_Un: case Code.Conv_Ovf_U_Un:
                    Pop();
                    words += 1;
                    Push(Kind.I4);
                    Approximate(instruction, "checked conversion");
                    return 0;

                case Code.Ldobj:
                    Pop();
                    words += 2;
                    Push(KindOf((TypeReference)instruction.Operand));
                    return 0;
                case Code.Stobj:
                    PopMany(2);
                    words += IsValue((TypeReference)instruction.Operand) ? 2 : 1;
                    return 0;
                case Code.Cpobj:
                    PopMany(2);
                    words += 2;
                    Approximate(instruction, "cpobj");
                    return 0;
                case Code.Initobj:
                    Pop();
                    words += 3;
                    return 0;
                case Code.Castclass:
                case Code.Isinst:
                    Pop();
                    words += 2;
                    Push(Kind.O);
                    return 0;
                case Code.Box:
                    // Boxing an instantiated reference type leaves the reference unchanged.
                    Pop();
                    var boxed = (TypeReference)instruction.Operand;
                    if (!IsReference(boxed))
                    {
                        words += 2;
                        if (boxed.GetType() == typeof(TypeReference))
                            foreignBoxes.Add(new KeyValuePair<int, string>(instruction.Offset, boxed.FullName));
                    }
                    Push(Kind.O);
                    return 0;
                case Code.Unbox:
                    Pop();
                    words += 2;
                    Push(Kind.MP);
                    return 0;
                case Code.Unbox_Any:
                {
                    Pop();
                    var type = (TypeReference)instruction.Operand;
                    Kind kind = KindOf(type);
                    words += kind == Kind.O ? 2 : kind == Kind.VT ? 4 : 3;
                    Push(kind);
                    return 0;
                }
                case Code.Throw:
                case Code.Rethrow:
                case Code.Endfinally:
                    stack.Clear();
                    words += 1;
                    generating = false;
                    return 0;

                case Code.Ldfld:
                {
                    var field = (FieldReference)instruction.Operand;
                    bool receiverValue = Pop() == Kind.VT;
                    Kind fieldKind = FieldKind(field, field.DeclaringType);
                    words += receiverValue ? (fieldKind == Kind.VT ? 6 : 4) : (fieldKind == Kind.VT ? 4 : 2);
                    Push(fieldKind);
                    return 0;
                }
                case Code.Ldflda:
                    Pop();
                    words += 2;
                    Push(Kind.MP);
                    return 0;
                case Code.Stfld:
                    PopMany(2);
                    words += FieldKind((FieldReference)instruction.Operand, null) == Kind.VT ? 4 : 2;
                    return 0;
                case Code.Ldsfld:
                {
                    Kind kind = FieldKind((FieldReference)instruction.Operand, null);
                    words += kind == Kind.VT ? 4 : 3;
                    Push(kind);
                    return 0;
                }
                case Code.Ldsflda:
                    words += 2;
                    Push(Kind.MP);
                    return 0;
                case Code.Stsfld:
                    Pop();
                    words += FieldKind((FieldReference)instruction.Operand, null) == Kind.VT ? 4 : 2;
                    return 0;

                case Code.Newarr:
                    Pop();
                    words += 2;
                    Push(Kind.O);
                    return 0;
                case Code.Ldlen:
                    Pop();
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldelema:
                    IndexConversion(0);
                    PopMany(2);
                    words += 2;
                    Push(Kind.MP);
                    return 0;
                case Code.Ldelem_I1: case Code.Ldelem_U1: case Code.Ldelem_I2: case Code.Ldelem_U2:
                case Code.Ldelem_I4: case Code.Ldelem_U4: case Code.Ldelem_I:
                    Element(Kind.I4);
                    return 0;
                case Code.Ldelem_I8:
                    Element(Kind.I8);
                    return 0;
                case Code.Ldelem_R4: case Code.Ldelem_R8:
                    Element(Kind.R8);
                    return 0;
                case Code.Ldelem_Ref:
                    Element(Kind.O);
                    return 0;
                case Code.Ldelem_Any:
                {
                    Kind kind = KindOf((TypeReference)instruction.Operand);
                    IndexConversion(0);
                    PopMany(2);
                    words += kind == Kind.VT ? 4 : 1;
                    Push(kind);
                    return 0;
                }
                case Code.Stelem_I: case Code.Stelem_I1: case Code.Stelem_I2: case Code.Stelem_I4:
                case Code.Stelem_I8: case Code.Stelem_R4: case Code.Stelem_R8: case Code.Stelem_Ref:
                    IndexConversion(1);
                    PopMany(3);
                    words += 1;
                    return 0;
                case Code.Stelem_Any:
                    IndexConversion(1);
                    words += KindOf((TypeReference)instruction.Operand) == Kind.VT ? 4 : 1;
                    PopMany(3);
                    return 0;

                case Code.Ldtoken:
                    words += 2;
                    Push(Kind.VT);
                    return 0;
                case Code.Ldftn:
                    words += 2;
                    Push(Kind.I4);
                    return 0;
                case Code.Ldvirtftn:
                    Pop();
                    words += 2;
                    Push(Kind.I4);
                    return 0;
                case Code.Sizeof:
                    words += 3;
                    Push(Kind.I4);
                    return 0;
                case Code.Localloc:
                    Pop();
                    words += 1;
                    Push(Kind.I4);
                    return 0;
                default:
                    throw new NotSupportedException("The translator layout has no rule for " + instruction.OpCode.Name
                        + " in " + method.FullName);
            }
        }

        private int Call(Collection<Instruction> instructions, int index)
        {
            var instruction = instructions[index];
            var callee = (MethodReference)instruction.Operand;
            bool virtualCall = instruction.OpCode.Code == Code.Callvirt;
            int arguments = callee.Parameters.Count + (callee.HasThis ? 1 : 0);
            var previous = instruction.Previous;
            bool constrained = previous != null && previous.OpCode.Code == Code.Constrained;

            if (IsIntrinsic(callee))
            {
                PopMany(arguments);
                operations[instruction.Offset] = words;
                words += 1;
                returns[instruction.Offset] = words;
                PushResult(callee.ReturnType, callee);
                return 0;
            }

            MethodDefinition target = Resolve(callee);
            if (!constrained && target != null && target.HasBody && (!virtualCall || !target.IsVirtual)
                && !target.IsPInvokeImpl && !target.IsInternalCall)
            {
                var next = index + 1 < instructions.Count ? instructions[index + 1] : null;
                if (target == method && next != null && next.OpCode.Code == Code.Ret)
                {
                    for (int parameter = callee.Parameters.Count - 1; parameter >= 0; --parameter)
                        words += Bound(callee.Parameters[parameter].ParameterType, callee) == Kind.VT ? 4 : 2;
                    if (callee.HasThis)
                        words += 1;
                    words += 2;
                    PopMany(arguments);
                    return blockStarts.Contains(next.Offset) ? 0 : 1;
                }
                var code = target.Body.Instructions;
                if (code.Count > 0 && code[0].OpCode.Code == Code.Ret)
                {
                    words += callee.Parameters.Count;
                    if (HasValueParameter(callee.Parameters, callee))
                        words += 4;
                    if (callee.HasThis)
                        words += virtualCall ? 2 : 1;
                    PopMany(arguments);
                    return 0;
                }
                if (TryInlineAccessor(target, callee))
                    return 0;
            }

            PopMany(arguments);
            operations[instruction.Offset] = words;
            if (constrained)
            {
                // A value type that implements the method itself is called directly.
                var type = (TypeReference)previous.Operand;
                words += IsValue(type) && ImplementsDirectly(type, callee) ? 3 : 5;
            }
            else
            {
                words += virtualCall ? 4 : 2;
            }
            returns[instruction.Offset] = words;
            if (HasValueParameter(callee.Parameters, callee) || Bound(callee.ReturnType, callee) == Kind.VT)
                words += 4;
            PushResult(callee.ReturnType, callee);
            return 0;
        }

        private bool TryInlineAccessor(MethodDefinition target, MethodReference callee)
        {
            var body = target.Body;
            if (body.HasExceptionHandlers || body.HasVariables)
                return false;
            var code = body.Instructions;
            int size = body.CodeSize;
            int parameters = callee.Parameters.Count;
            int receiver = callee.HasThis ? 1 : 0;
            // Fields of a generic type take their kind from the instantiation being called.
            var owner = callee.DeclaringType;
            if (size == 6 && parameters == 0 && Matches(code, Code.Ldsfld, Code.Ret))
            {
                PopMany(receiver);
                words += receiver;
                StaticLoad((FieldReference)code[0].Operand, owner);
                return true;
            }
            if (size == 7 && parameters == 0 && code[0].OpCode.Code == Code.Ldarg_0
                && Matches(code, Code.Ldarg_0, Code.Ldfld, Code.Ret))
            {
                InstanceLoad((FieldReference)code[1].Operand, owner);
                return true;
            }
            if (size == 8 && parameters == 1 && Matches(code, Code.Ldarg_0, Code.Ldarg_1, Code.Stfld, Code.Ret))
            {
                PopMany(2);
                words += FieldKind((FieldReference)code[2].Operand, owner) == Kind.VT ? 4 : 2;
                return true;
            }
            if (size == 8 && parameters == 0 && Matches(code, Code.Volatile, Code.Ldsfld, Code.Ret))
            {
                PopMany(receiver);
                words += receiver;
                StaticLoad((FieldReference)code[1].Operand, owner);
                return true;
            }
            if (size == 11 && parameters == 0 && Matches(code, Code.Ldsfld, Code.Ldfld, Code.Ret))
            {
                PopMany(receiver);
                words += receiver;
                StaticLoad((FieldReference)code[0].Operand, owner);
                InstanceLoad((FieldReference)code[1].Operand, owner);
                return true;
            }
            return false;
        }

        private void StaticLoad(FieldReference field, TypeReference owner)
        {
            Kind kind = FieldKind(field, owner);
            words += kind == Kind.VT ? 4 : 3;
            Push(kind);
        }

        private void InstanceLoad(FieldReference field, TypeReference owner)
        {
            bool receiverValue = Pop() == Kind.VT;
            Kind kind = FieldKind(field, owner);
            words += receiverValue ? (kind == Kind.VT ? 6 : 4) : (kind == Kind.VT ? 4 : 2);
            Push(kind);
        }

        private Kind FieldKind(FieldReference field, TypeReference owner)
        {
            return KindOf(Bind(field.FieldType, owner ?? field.DeclaringType, null));
        }

        private Kind Bound(TypeReference type, MethodReference member)
        {
            return KindOf(Bind(type, member.DeclaringType, member as GenericInstanceMethod));
        }

        // Replaces a generic parameter by the argument of the instantiated type or method.
        private static TypeReference Bind(TypeReference type, TypeReference owner, GenericInstanceMethod generic)
        {
            var parameter = type as GenericParameter;
            if (parameter == null)
                return type;
            if (parameter.Type == GenericParameterType.Method)
                return generic != null && parameter.Position < generic.GenericArguments.Count
                    ? generic.GenericArguments[parameter.Position] : type;
            var instance = owner as GenericInstanceType;
            return instance != null && parameter.Position < instance.GenericArguments.Count
                ? instance.GenericArguments[parameter.Position] : type;
        }

        private static bool Matches(Collection<Instruction> code, params Code[] expected)
        {
            if (code.Count != expected.Length)
                return false;
            for (int index = 0; index < expected.Length; ++index)
                if (code[index].OpCode.Code != expected[index])
                    return false;
            return true;
        }

        private static bool IsIntrinsic(MethodReference callee)
        {
            string type = callee.DeclaringType.FullName;
            string name = callee.Name;
            if (type == "System.String")
                return name == "get_Chars" || name == "get_Length";
            if (type == "System.Array")
                return name == "get_Rank" || name == "get_Length";
            return type == "Sims3.SimIFace.Simulator" && (name == "Sleep" || name == "CheckYieldingContext");
        }

        private void Branch(Instruction instruction)
        {
            var target = (Instruction)instruction.Operand;
            if (target.Offset > instruction.Offset)
            {
                Remember(target);
                words += method.Body.CodeSize <= 25000 ? 2 : 3;
            }
            else
            {
                words += starts[target.Offset] - words >= -32768 ? 2 : 3;
            }
        }

        private void Remember(Instruction target)
        {
            if (target.Offset > 0 && !entryStacks.ContainsKey(target.Offset))
                entryStacks[target.Offset] = stack.ToArray();
        }

        private void Element(Kind kind)
        {
            IndexConversion(0);
            PopMany(2);
            words += 1;
            Push(kind);
        }

        private void IndexConversion(int depth)
        {
            if (stack.Count > depth && Top(depth) == Kind.I8)
                words += 1;
        }

        private void LoadArgument(int index)
        {
            if (method.HasThis && index == 0)
            {
                words += 1;
                Push(method.DeclaringType.IsValueType ? Kind.MP : Kind.O);
                return;
            }
            Kind kind = KindOf(method.Parameters[index - (method.HasThis ? 1 : 0)].ParameterType);
            words += kind == Kind.VT ? 4 : 2;
            Push(kind);
        }

        private void StoreArgument(int index)
        {
            Pop();
            if (method.HasThis && index == 0)
            {
                words += 1;
                return;
            }
            words += KindOf(method.Parameters[index - (method.HasThis ? 1 : 0)].ParameterType) == Kind.VT ? 4 : 2;
        }

        private void LoadLocal(int index, Instruction instruction)
        {
            Kind kind = KindOf(method.Body.Variables[index].VariableType);
            if (lastStoreLocal == index && lastStoreNarrowable && !blockStarts.Contains(instruction.Offset)
                && lastStart >= 0)
            {
                // The preceding store keeps its value on the stack instead.
                lastStoreLocal = -1;
                Push(kind);
                return;
            }
            words += kind == Kind.VT ? 4 : 2;
            Push(kind);
        }

        private void StoreLocal(int index)
        {
            Pop();
            Kind kind = KindOf(method.Body.Variables[index].VariableType);
            words += kind == Kind.VT ? 4 : 2;
            lastStoreLocal = index;
            lastStoreNarrowable = kind == Kind.O || IsFullWord(method.Body.Variables[index].VariableType);
        }

        // Only 32-bit integers and object references keep a stored value for the next load.
        private static bool IsFullWord(TypeReference type)
        {
            if (type.IsByReference || type.IsPointer)
                return false;
            switch (type.MetadataType)
            {
                case MetadataType.Int32: case MetadataType.UInt32: case MetadataType.IntPtr: case MetadataType.UIntPtr:
                    return true;
                case MetadataType.ValueType:
                    break;
                default:
                    return false;
            }
            TypeDefinition definition;
            try
            {
                definition = type.Resolve();
            }
            catch (AssemblyResolutionException)
            {
                return false;
            }
            if (definition == null || !definition.IsEnum)
                return false;
            foreach (var field in definition.Fields)
                if (!field.IsStatic)
                    return IsFullWord(field.FieldType);
            return false;
        }

        private static bool IsStoreLocal(Code code)
        {
            return code == Code.Stloc_0 || code == Code.Stloc_1 || code == Code.Stloc_2 || code == Code.Stloc_3
                || code == Code.Stloc_S || code == Code.Stloc;
        }

        private int ArgumentIndex(Instruction instruction)
        {
            switch (instruction.OpCode.Code)
            {
                case Code.Ldarg_0: return 0;
                case Code.Ldarg_1: return 1;
                case Code.Ldarg_2: return 2;
                case Code.Ldarg_3: return 3;
            }
            var parameter = (ParameterDefinition)instruction.Operand;
            return parameter.Index + (method.HasThis ? 1 : 0) - (parameter == method.Body.ThisParameter ? 1 : 0);
        }

        private static int LocalIndex(Instruction instruction)
        {
            switch (instruction.OpCode.Code)
            {
                case Code.Ldloc_0: case Code.Stloc_0: return 0;
                case Code.Ldloc_1: case Code.Stloc_1: return 1;
                case Code.Ldloc_2: case Code.Stloc_2: return 2;
                case Code.Ldloc_3: case Code.Stloc_3: return 3;
            }
            return ((VariableDefinition)instruction.Operand).Index;
        }

        private Kind Top(int depth)
        {
            return stack[stack.Count - 1 - depth].Kind;
        }

        private void Push(Kind kind)
        {
            stack.Add(new Slot(kind));
        }

        private Kind Pop()
        {
            if (stack.Count == 0)
                throw new InvalidOperationException("The translator layout lost the evaluation stack in " + method.FullName);
            Kind kind = Top(0);
            stack.RemoveAt(stack.Count - 1);
            return kind;
        }

        private void PopMany(int count)
        {
            for (int index = 0; index < count; ++index)
                Pop();
        }

        private void PushResult(TypeReference type)
        {
            if (type.MetadataType != MetadataType.Void)
                Push(KindOf(type));
        }

        private void PushResult(TypeReference type, MethodReference member)
        {
            if (type.MetadataType != MetadataType.Void)
                Push(Bound(type, member));
        }

        private void Approximate(Instruction instruction, string what)
        {
            approximations.Add("IL_" + instruction.Offset.ToString("x4") + " " + what);
        }

        private bool HasValueParameter(IEnumerable<ParameterDefinition> parameters, MethodReference member)
        {
            foreach (var parameter in parameters)
                if ((member == null ? KindOf(parameter.ParameterType) : Bound(parameter.ParameterType, member)) == Kind.VT)
                    return true;
            return false;
        }

        private bool IsReference(TypeReference type)
        {
            if (type.IsGenericParameter)
                return KindOf(type) == Kind.O;
            switch (type.MetadataType)
            {
                case MetadataType.String: case MetadataType.Object: case MetadataType.Array:
                    return true;
                case MetadataType.Class: case MetadataType.GenericInstance:
                    return KindOf(type) == Kind.O && !type.IsValueType;
            }
            return false;
        }

        private bool IsValue(TypeReference type)
        {
            return KindOf(type) == Kind.VT;
        }

        private static bool ImplementsDirectly(TypeReference type, MethodReference callee)
        {
            TypeDefinition definition;
            try
            {
                definition = type.Resolve();
            }
            catch (AssemblyResolutionException)
            {
                return false;
            }
            if (definition == null)
                return false;
            string qualified = callee.DeclaringType.Resolve() == null ? callee.Name
                : callee.DeclaringType.Resolve().FullName + "." + callee.Name;
            foreach (var candidate in definition.Methods)
            {
                if (candidate.IsStatic || candidate.Parameters.Count != callee.Parameters.Count)
                    continue;
                if (candidate.Name == callee.Name || candidate.Name == qualified)
                    return true;
                foreach (var overridden in candidate.Overrides)
                    if (overridden.Name == callee.Name && overridden.DeclaringType.Name == callee.DeclaringType.Name)
                        return true;
            }
            return false;
        }

        private static MethodDefinition Resolve(MethodReference method)
        {
            try
            {
                return method.Resolve();
            }
            catch (AssemblyResolutionException)
            {
                return null;
            }
        }

        private Kind KindOf(TypeReference type)
        {
            if (type.IsByReference)
                return Kind.MP;
            if (type.IsPointer || type.IsFunctionPointer)
                return Kind.I4;
            // Cecil calls a foreign type a class until it reads a signature that names it as a
            // value, so only the definition below gives the same answer every time.
            switch (type.MetadataType)
            {
                case MetadataType.Boolean: case MetadataType.Char: case MetadataType.SByte: case MetadataType.Byte:
                case MetadataType.Int16: case MetadataType.UInt16: case MetadataType.Int32: case MetadataType.UInt32:
                case MetadataType.IntPtr: case MetadataType.UIntPtr:
                    return Kind.I4;
                case MetadataType.Int64: case MetadataType.UInt64:
                    return Kind.I8;
                case MetadataType.Single: case MetadataType.Double:
                    return Kind.R8;
                case MetadataType.String: case MetadataType.Object: case MetadataType.Array:
                    return Kind.O;
                case MetadataType.Void:
                    return Kind.O;
                case MetadataType.TypedByReference:
                    return Kind.VT;
            }
            if (type.IsGenericParameter)
            {
                Approximate(method.Body.Instructions[0], "generic parameter " + type.Name);
                return Kind.O;
            }
            var instance = type as GenericInstanceType;
            TypeDefinition definition;
            try
            {
                definition = (instance != null ? instance.ElementType : type).Resolve();
            }
            catch (AssemblyResolutionException)
            {
                definition = null;
            }
            if (definition == null)
            {
                Approximate(method.Body.Instructions[0], "unresolved type " + type.FullName);
                return type.IsValueType ? Kind.VT : Kind.O;
            }
            if (!definition.IsValueType)
                return Kind.O;
            if (definition.IsEnum)
            {
                foreach (var field in definition.Fields)
                    if (!field.IsStatic)
                        return KindOf(field.FieldType);
            }
            switch (definition.FullName)
            {
                case "System.Boolean": case "System.Char": case "System.SByte": case "System.Byte":
                case "System.Int16": case "System.UInt16": case "System.Int32": case "System.UInt32":
                case "System.IntPtr": case "System.UIntPtr":
                    return Kind.I4;
                case "System.Int64": case "System.UInt64":
                    return Kind.I8;
                case "System.Single": case "System.Double":
                    return Kind.R8;
            }
            return Kind.VT;
        }
    }
}
