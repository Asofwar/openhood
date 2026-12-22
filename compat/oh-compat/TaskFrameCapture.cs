using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Publishes managed values at calls that can suspend a simulation worker.</summary>
    public static class TaskFrameCapture
    {
        internal sealed class Activation
        {
            internal int Site;
            internal RuntimeMethodHandle Handle;
            internal object Receiver;
            internal object[] Values;
            internal object[] Evaluation;
            internal IntPtr[] Addresses;
            internal object[] Writes;
            internal SavedTaskFrame Restored;

            internal MethodBase Method
            {
                get { return Restored == null ? MethodBase.GetMethodFromHandle(Handle) : Restored.Method; }
            }
        }

        private sealed class Write
        {
            internal object Value;
        }

        private sealed class Layout
        {
            internal int[] Calls;
            internal int[] Loaded;
            internal uint? Checksum;
        }

        private sealed class Edge
        {
            internal MethodDefinition Caller;
            internal Instruction Call;
        }

        private static readonly Dictionary<Tuple<Guid, string>, Layout> layouts =
            new Dictionary<Tuple<Guid, string>, Layout>();
        private static readonly Dictionary<int, int> ordinals = new Dictionary<int, int>();
        private static readonly HashSet<int> sleepSites = new HashSet<int>();
        private static readonly HashSet<Guid> capturedModules = new HashSet<Guid>();
        private static readonly Dictionary<OpCode, OpCode> wide = WideBranches();
        private static readonly Dictionary<string, MethodReference> helpers =
            new Dictionary<string, MethodReference>(StringComparer.Ordinal);
        private static ModuleDefinition helperModule;
        private static int nextSite;
        [ThreadStatic] private static List<Activation> active;
        [ThreadStatic] private static Dictionary<int, List<object>> operands;

        private static Tuple<Guid, string> Key(MethodDefinition method)
        {
            return Tuple.Create(method.Module.Mvid, method.FullName);
        }

        internal static bool TryChecksum(MethodBase method, out uint checksum)
        {
            checksum = 0;
            if (layouts.Count == 0 || method == null || method.Module.Assembly.ReflectionOnly
                || !capturedModules.Contains(method.Module.ModuleVersionId))
                return false;
            var source = SavedTaskLayout.Find(method);
            Layout layout;
            if (source == null || !layouts.TryGetValue(Key(source), out layout) || !layout.Checksum.HasValue)
                return false;
            checksum = layout.Checksum.Value;
            return true;
        }

        internal static int[] Map(MethodDefinition method)
        {
            Layout layout;
            return layouts.TryGetValue(Key(method), out layout) ? layout.Loaded : null;
        }

        internal static int Site(MethodDefinition method, int ordinal)
        {
            Layout layout;
            return layouts.TryGetValue(Key(method), out layout) ? layout.Calls[ordinal] : 0;
        }

        // Read the original body while its RVA still belongs to the input image.
        // This keeps saved checksums independent of the added capture instructions.
        private static uint? Checksum(byte[] image, MethodDefinition method)
        {
            int table = BitConverter.ToInt32(image, 0x3c) + 4;
            int sections = BitConverter.ToUInt16(image, table + 2);
            int section = table + 20 + BitConverter.ToUInt16(image, table + 16);
            for (int i = 0; i < sections; ++i, section += 40)
            {
                long delta = method.RVA - (long)BitConverter.ToUInt32(image, section + 12);
                if (delta < 0 || delta >= BitConverter.ToUInt32(image, section + 16))
                    continue;
                long start = BitConverter.ToUInt32(image, section + 20) + delta;
                if (start < 0 || start + 2 > image.Length)
                    return null;
                int offset = (int)start;
                int format = image[offset] & 3;
                if (format != 2 && format != 3)
                    return null;
                offset += format == 2 ? 1 : (image[offset + 1] >> 4) * 4;
                int size = method.Body.CodeSize;
                if (size < 1 || offset > image.Length - size)
                    return null;
                byte[] body = new byte[size];
                Buffer.BlockCopy(image, offset, body, 0, size);
                uint result;
                if (AssemblyRewriter.TryChecksumCil(body, out result))
                    return result;
                return null;
            }
            return null;
        }

        private static Dictionary<OpCode, OpCode> WideBranches()
        {
            var codes = typeof(OpCodes).GetFields(BindingFlags.Public | BindingFlags.Static)
                .Where(field => field.FieldType == typeof(OpCode)).Select(field => (OpCode)field.GetValue(null)).ToList();
            return codes.Where(code => code.OperandType == OperandType.ShortInlineBrTarget).ToDictionary(
                code => code, code => codes.Single(other => other.Name == code.Name.Substring(0, code.Name.Length - 2)));
        }

        private static bool Simulation(MethodReference method)
        {
            return method.Parameters.Count == 0 && method.ReturnType.MetadataType == MetadataType.Void
                && (method.Name == "Simulate" || method.Name.EndsWith(".Simulate", StringComparison.Ordinal));
        }

        private static bool Simulation(MethodBase method)
        {
            var info = method as MethodInfo;
            return info != null && info.ReturnType == typeof(void) && info.GetParameters().Length == 0
                && (info.Name == "Simulate" || info.Name.EndsWith(".Simulate", StringComparison.Ordinal));
        }

        private static bool Sleep(MethodReference method)
        {
            return method.Name == "Sleep" && method.DeclaringType.FullName == "Sims3.SimIFace.Simulator"
                && method.Parameters.Count == 1 && method.Parameters[0].ParameterType.MetadataType == MetadataType.UInt32;
        }

        // Follow direct calls out of simulation entries. Reverse reachability from
        // the sleep and virtual simulation calls excludes unrelated hot methods.
        internal static bool Rewrite(ModuleDefinition module, byte[] image)
        {
            string name = module.Assembly.Name.Name;
            if ((name != "ScriptCore" && name != "Sims3GameplaySystems" && name != "Sims3GameplayObjects"
                && name != "Sims3StoreObjects") || module.Assembly.Name.HasPublicKey
                || (module.Attributes & ModuleAttributes.StrongNameSigned) != 0)
                return false;
            var work = new Queue<MethodDefinition>(module.GetTypes().SelectMany(t => t.Methods)
                .Where(method => method.HasBody && Simulation(method)));
            var seen = new HashSet<MethodDefinition>();
            var incoming = new Dictionary<MethodDefinition, List<Edge>>();
            var selected = new Dictionary<MethodDefinition, HashSet<Instruction>>();
            var reachable = new Queue<Edge>();
            while (work.Count != 0)
            {
                var method = work.Dequeue();
                if (!seen.Add(method))
                    continue;
                foreach (var call in method.Body.Instructions)
                {
                    if (call.OpCode != OpCodes.Call && call.OpCode != OpCodes.Callvirt)
                        continue;
                    var target = (MethodReference)call.Operand;
                    if (Sleep(target) || Simulation(target))
                    {
                        reachable.Enqueue(new Edge { Caller = method, Call = call });
                        continue;
                    }
                    var local = target.GetElementMethod() as MethodDefinition;
                    if (local == null || local.Module != module || !local.HasBody || local.IsConstructor
                        || local.Name == "RestoreSavedTaskContext")
                        continue;
                    List<Edge> edges;
                    if (!incoming.TryGetValue(local, out edges))
                        incoming.Add(local, edges = new List<Edge>());
                    edges.Add(new Edge { Caller = method, Call = call });
                    if (!seen.Contains(local))
                        work.Enqueue(local);
                }
            }

            while (reachable.Count != 0)
            {
                var edge = reachable.Dequeue();
                HashSet<Instruction> calls;
                if (!selected.TryGetValue(edge.Caller, out calls))
                {
                    selected.Add(edge.Caller, calls = new HashSet<Instruction>());
                    List<Edge> callers;
                    if (incoming.TryGetValue(edge.Caller, out callers))
                        foreach (var caller in callers)
                            reachable.Enqueue(caller);
                }
                calls.Add(edge.Call);
            }
            bool changed = false;
            foreach (var pair in selected)
                changed |= Instrument(pair.Key, pair.Value, image);
            helpers.Clear();
            helperModule = null;
            return changed;
        }

        private static bool Unsupported(TypeReference type)
        {
            if (type.IsByReference)
                type = ((ByReferenceType)type).ElementType;
            return type.IsPointer || type is PinnedType || type.IsFunctionPointer || type.MetadataType == MetadataType.TypedByReference;
        }

        private static bool Instrument(MethodDefinition method, HashSet<Instruction> calls, byte[] image)
        {
            var body = method.Body;
            var slots = method.Parameters.Select(parameter => parameter.ParameterType)
                .Concat(body.Variables.Select(variable => variable.VariableType)).ToArray();
            if ((!method.IsStatic && method.DeclaringType.IsValueType) || slots.Any(Unsupported)
                || method.HasGenericParameters || method.DeclaringType.HasGenericParameters
                || (!body.InitLocals && body.Variables.Count != 0))
                return false;
            var original = body.Instructions.ToArray();
            var layout = new Layout { Calls = new int[original.Length], Checksum = Checksum(image, method) };
            if (!layout.Checksum.HasValue)
                return false;
            var targets = new Dictionary<Instruction, Instruction>();
            var boundaries = new HashSet<Instruction>();
            foreach (var instruction in original)
            {
                var target = instruction.Operand as Instruction;
                if (target != null)
                    boundaries.Add(target);
                var choices = instruction.Operand as Instruction[];
                if (choices != null)
                    boundaries.UnionWith(choices);
            }
            foreach (var handler in body.ExceptionHandlers)
            {
                boundaries.Add(handler.TryStart);
                boundaries.Add(handler.HandlerStart);
                boundaries.Add(handler.FilterStart);
            }
            var captures = new Dictionary<int, List<Instruction>>();
            for (int i = 0; i < original.Length; ++i)
            {
                var call = original[i];
                if (!calls.Contains(call) || call.Next == null
                    || (call.Previous != null && call.Previous.OpCode.OpCodeType == OpCodeType.Prefix))
                    continue;
                int site = ++nextSite;
                layout.Calls[i] = site;
                ordinals.Add(site, i);
                if (Sleep((MethodReference)call.Operand))
                    sleepSites.Add(site);
                captures.Add(site, OperandSources(call, boundaries));
            }
            // Collect the additions and place them in one pass. A long method has thousands of them,
            // and every insertion into the body moves all instructions behind it.
            var before = new Dictionary<Instruction, List<Instruction>>();
            var after = new Dictionary<Instruction, List<Instruction>>();
            foreach (var pair in captures)
                CaptureOperands(method, pair.Key, pair.Value, after);
            foreach (var pair in captures)
            {
                var call = original[ordinals[pair.Key]];
                targets.Add(call, InstrumentCall(method, slots, call, pair.Key, before, after));
            }
            if (targets.Count == 0)
                return false;
            // A throw bypasses the normal Leave after the call. Clean up only
            // on entry to handlers whose protected range contains such a call.
            // The exception object, when present, stays below the helper argument.
            foreach (var handler in body.ExceptionHandlers)
            {
                if (!calls.Any(call => call.Offset >= handler.TryStart.Offset
                    && (handler.TryEnd == null || call.Offset < handler.TryEnd.Offset)))
                    continue;
                var load = Instruction.Create(OpCodes.Ldtoken, method);
                Lead(before, handler.HandlerStart, new List<Instruction>
                    { load, Instruction.Create(OpCodes.Call, Helper(method.Module, "Unwind")) });
                targets[handler.HandlerStart] = load;
            }
            body.Instructions.Clear();
            foreach (var instruction in original)
            {
                List<Instruction> items;
                if (before.TryGetValue(instruction, out items))
                    foreach (var item in items)
                        body.Instructions.Add(item);
                body.Instructions.Add(instruction);
                if (after.TryGetValue(instruction, out items))
                    foreach (var item in items)
                        body.Instructions.Add(item);
            }
            foreach (var instruction in original)
            {
                var destination = instruction.Operand as Instruction;
                var choices = instruction.Operand as Instruction[];
                if (destination != null)
                    instruction.Operand = Target(targets, destination);
                if (choices != null)
                    for (int i = 0; i < choices.Length; ++i)
                        choices[i] = Target(targets, choices[i]);
                OpCode longer;
                if (wide.TryGetValue(instruction.OpCode, out longer))
                    instruction.OpCode = longer;
            }
            foreach (var handler in body.ExceptionHandlers)
            {
                handler.TryStart = Target(targets, handler.TryStart);
                handler.TryEnd = Target(targets, handler.TryEnd);
                handler.HandlerStart = Target(targets, handler.HandlerStart);
                handler.HandlerEnd = Target(targets, handler.HandlerEnd);
                handler.FilterStart = Target(targets, handler.FilterStart);
            }
            var indices = body.Instructions.Select((item, index) => new { item, index })
                .ToDictionary(pair => pair.item, pair => pair.index);
            layout.Loaded = original.Select(instruction => indices[instruction]).ToArray();
            layouts[Key(method)] = layout;
            capturedModules.Add(method.Module.Mvid);
            return true;
        }

        // A later addition at the same place comes first.
        private static void Lead(Dictionary<Instruction, List<Instruction>> added, Instruction place,
            List<Instruction> items)
        {
            List<Instruction> rest;
            if (added.TryGetValue(place, out rest))
                items.AddRange(rest);
            added[place] = items;
        }

        private static MethodReference Helper(ModuleDefinition module, string name)
        {
            if (helperModule != module)
            {
                helperModule = module;
                helpers.Clear();
            }
            MethodReference method;
            if (!helpers.TryGetValue(name, out method))
                helpers.Add(name, method = module.ImportReference(typeof(TaskFrameCapture).GetMethod(name)));
            return method;
        }

        private static Instruction Target(Dictionary<Instruction, Instruction> targets, Instruction destination)
        {
            Instruction result;
            return destination != null && targets.TryGetValue(destination, out result) ? result : destination;
        }

        private static Instruction Load(MethodDefinition method, int index, bool address)
        {
            if (index < method.Parameters.Count)
                return Instruction.Create(address ? OpCodes.Ldarga : OpCodes.Ldarg, method.Parameters[index]);
            return Instruction.Create(address ? OpCodes.Ldloca : OpCodes.Ldloc,
                method.Body.Variables[index - method.Parameters.Count]);
        }

        // Walk the straight-line expression backwards. A producer whose result is
        // still on the stack below all call arguments is part of the saved frame.
        private static List<Instruction> OperandSources(Instruction call, HashSet<Instruction> boundaries)
        {
            var target = (MethodReference)call.Operand;
            int needed = target.Parameters.Count + (target.HasThis ? 1 : 0);
            var results = new List<Instruction>();
            for (var next = call; next.Previous != null && !boundaries.Contains(next); next = next.Previous)
            {
                var op = next.Previous;
                if (op.OpCode.FlowControl != FlowControl.Next && op.OpCode.FlowControl != FlowControl.Call)
                    break;
                int pushes, pops;
                var callee = op.Operand as MethodReference;
                if (op.OpCode.FlowControl == FlowControl.Call)
                {
                    if (callee == null)
                        return null;
                    pushes = op.OpCode == OpCodes.Newobj || callee.ReturnType.MetadataType != MetadataType.Void ? 1 : 0;
                    pops = callee.Parameters.Count + (callee.HasThis && op.OpCode != OpCodes.Newobj ? 1 : 0);
                }
                else
                {
                    var pop = op.OpCode.StackBehaviourPop;
                    var push = op.OpCode.StackBehaviourPush;
                    if (pop == StackBehaviour.Varpop || push == StackBehaviour.Varpush)
                        return null;
                    pops = pop == StackBehaviour.Pop0 ? 0 : pop.ToString().Split('_').Length;
                    pushes = push == StackBehaviour.Push0 ? 0 : (push == StackBehaviour.Push1_push1 ? 2 : 1);
                }
                if (pushes > needed)
                {
                    if (pushes != 1)
                        return null;
                    results.Add(op);
                    needed = pops;
                }
                else
                    needed += pops - pushes;
            }
            results.Reverse();
            return results;
        }

        private static TypeReference OperandTypeOf(MethodDefinition owner, Instruction op)
        {
            var types = owner.Module.TypeSystem;
            switch (op.OpCode.Code)
            {
                case Code.Ldarg_0: case Code.Ldarg_1: case Code.Ldarg_2: case Code.Ldarg_3:
                    int index = (int)op.OpCode.Code - (int)Code.Ldarg_0 - (owner.IsStatic ? 0 : 1);
                    return index < 0 ? owner.DeclaringType : owner.Parameters[index].ParameterType;
                case Code.Ldarg: case Code.Ldarg_S: return ((ParameterDefinition)op.Operand).ParameterType;
                case Code.Ldloc_0: case Code.Ldloc_1: case Code.Ldloc_2: case Code.Ldloc_3:
                    return owner.Body.Variables[(int)op.OpCode.Code - (int)Code.Ldloc_0].VariableType;
                case Code.Ldloc: case Code.Ldloc_S: return ((VariableDefinition)op.Operand).VariableType;
                case Code.Ldfld: case Code.Ldsfld: return ((FieldReference)op.Operand).FieldType;
                case Code.Newobj: return ((MethodReference)op.Operand).DeclaringType;
                case Code.Call: case Code.Callvirt: return ((MethodReference)op.Operand).ReturnType;
                case Code.Ldc_I4_M1: case Code.Ldc_I4_0: case Code.Ldc_I4_1: case Code.Ldc_I4_2:
                case Code.Ldc_I4_3: case Code.Ldc_I4_4: case Code.Ldc_I4_5: case Code.Ldc_I4_6:
                case Code.Ldc_I4_7: case Code.Ldc_I4_8: case Code.Ldc_I4: case Code.Ldc_I4_S:
                case Code.Conv_I4: case Code.Conv_U4: return types.Int32;
                case Code.Ldc_I8: case Code.Conv_I8: case Code.Conv_U8: return types.Int64;
                case Code.Ldc_R4: case Code.Conv_R4: return types.Single;
                case Code.Ldc_R8: case Code.Conv_R8: return types.Double;
                case Code.Ldnull: case Code.Ldstr: case Code.Box: case Code.Castclass:
                case Code.Isinst: case Code.Newarr: case Code.Ldelem_Ref: return types.Object;
                default: return null;
            }
        }

        private static void CaptureOperands(MethodDefinition owner, int site, List<Instruction> sources,
            Dictionary<Instruction, List<Instruction>> after)
        {
            if (sources == null || sources.Count == 0)
                return;
            var types = sources.Select(source => OperandTypeOf(owner, source)).ToArray();
            if (types.Any(type => type == null || type.IsByReference || type.ContainsGenericParameter || Unsupported(type)))
                return;
            var remember = Helper(owner.Module, "Remember");
            for (int i = 0; i < types.Length; ++i)
            {
                var il = new List<Instruction>();
                il.Add(Instruction.Create(OpCodes.Dup));
                if (types[i].IsValueType)
                    il.Add(Instruction.Create(OpCodes.Box, types[i]));
                il.Add(Instruction.Create(OpCodes.Ldc_I4, site));
                il.Add(Instruction.Create(OpCodes.Ldc_I4, i));
                il.Add(Instruction.Create(OpCodes.Call, remember));
                Lead(after, sources[i], il);
            }
        }

        /// <summary>Copy one pending evaluation operand without consuming it.</summary>
        public static void Remember(object value, int site, int index)
        {
            if (operands == null)
                operands = new Dictionary<int, List<object>>();
            List<object> values;
            if (index == 0)
                operands[site] = values = new List<object>();
            else if (!operands.TryGetValue(site, out values) || values.Count != index)
                return;
            values.Add(value);
        }

        private static Instruction InstrumentCall(MethodDefinition method, TypeReference[] slots,
            Instruction call, int site, Dictionary<Instruction, List<Instruction>> before,
            Dictionary<Instruction, List<Instruction>> after)
        {
            var module = method.Module;
            var il = new List<Instruction>();
            var start = Instruction.Create(OpCodes.Ldc_I4, site);
            il.Add(start);
            il.Add(Instruction.Create(OpCodes.Ldtoken, method));
            il.Add(Instruction.Create(method.IsStatic ? OpCodes.Ldnull : OpCodes.Ldarg_0));
            il.Add(Instruction.Create(OpCodes.Ldc_I4, slots.Length));
            il.Add(Instruction.Create(OpCodes.Newarr, module.TypeSystem.Object));
            for (int i = 0; i < slots.Length; ++i)
            {
                var type = slots[i];
                il.Add(Instruction.Create(OpCodes.Dup));
                il.Add(Instruction.Create(OpCodes.Ldc_I4, i));
                il.Add(Load(method, i, false));
                if (type.IsByReference)
                {
                    type = ((ByReferenceType)type).ElementType;
                    il.Add(Instruction.Create(OpCodes.Ldobj, type));
                }
                if (type.IsValueType || type.IsGenericParameter)
                    il.Add(Instruction.Create(OpCodes.Box, type));
                il.Add(Instruction.Create(OpCodes.Stelem_Ref));
            }
            var target = (MethodReference)call.Operand;
            if (slots.Any(slot => slot.IsByReference) || target.Parameters.Any(arg => arg.ParameterType.IsByReference))
            {
                // Compare addresses only while both managed frames are suspended. No
                // address is ever dereferenced, persisted or passed to native code.
                il.Add(Instruction.Create(OpCodes.Ldc_I4, slots.Length));
                il.Add(Instruction.Create(OpCodes.Newarr, module.TypeSystem.IntPtr));
                for (int i = 0; i < slots.Length; ++i)
                {
                    il.Add(Instruction.Create(OpCodes.Dup));
                    il.Add(Instruction.Create(OpCodes.Ldc_I4, i));
                    il.Add(Load(method, i, !slots[i].IsByReference));
                    il.Add(Instruction.Create(OpCodes.Conv_I));
                    il.Add(Instruction.Create(OpCodes.Stelem_I));
                }
            }
            else
                il.Add(Instruction.Create(OpCodes.Ldnull));
            il.Add(Instruction.Create(OpCodes.Call, Helper(module, "Enter")));

            // The pending call's return value stays beneath the write-back arguments.
            Lead(before, call, il);
            il = new List<Instruction>();
            var done = Instruction.Create(OpCodes.Pop);
            il.Add(Instruction.Create(OpCodes.Ldc_I4, site));
            il.Add(Instruction.Create(OpCodes.Call, Helper(module, "Leave")));
            if (slots.Length != 0)
            {
                il.Add(Instruction.Create(OpCodes.Dup));
                il.Add(Instruction.Create(OpCodes.Brfalse, done));
                var write = Helper(module, "Apply");
                for (int i = 0; i < slots.Length; ++i)
                {
                    var type = slots[i];
                    var apply = new GenericInstanceMethod(write);
                    apply.GenericArguments.Add(type.IsByReference ? ((ByReferenceType)type).ElementType : type);
                    il.Add(Instruction.Create(OpCodes.Dup));
                    il.Add(Instruction.Create(OpCodes.Ldc_I4, i));
                    il.Add(Load(method, i, !type.IsByReference));
                    il.Add(Instruction.Create(OpCodes.Call, apply));
                }
            }
            il.Add(done);
            Lead(after, call, il);
            return start;
        }

        /// <summary>Enter a call that can suspend the current managed worker.</summary>
        public static void Enter(int site, RuntimeMethodHandle method, object receiver, object[] values, IntPtr[] addresses)
        {
            if (active == null)
                active = new List<Activation>();
            List<object> evaluation;
            object[] collected = null;
            if (operands != null && operands.TryGetValue(site, out evaluation))
            {
                collected = evaluation.ToArray();
                operands.Remove(site);
            }
            active.Add(new Activation { Site = site, Handle = method,
                Receiver = receiver, Values = values, Addresses = addresses, Evaluation = collected });
        }

        /// <summary>Restore the caller's record when execution starts inside a nested pending call.</summary>
        public static void EnterRestored(SavedTaskStack stack, int frame, int site, IntPtr[] addresses)
        {
            var saved = stack.Frames[frame];
            if (active == null)
                active = new List<Activation>();
            active.Add(new Activation { Site = site, Receiver = saved.This,
                Values = (object[])saved.Values.Clone(), Restored = saved, Addresses = addresses });
        }

        internal static void Continue(SavedTaskStack stack, Action<SavedTaskStack> run)
        {
            // A proxy may already be inside its startup wait. Its startup frames
            // are not callers of the restored simulation entry.
            var previous = active;
            var pending = operands;
            active = null;
            operands = null;
            try { run(stack); }
            finally { active = previous; operands = pending; }
        }

        /// <summary>Drop calls abandoned by a catch, fault or finally handler.</summary>
        public static void Unwind(RuntimeMethodHandle owner)
        {
            if (active == null || active.Count == 0)
                return;
            int last = -1;
            for (int i = active.Count - 1; i >= 0; --i)
            {
                var entry = active[i];
                var handle = entry.Restored == null ? entry.Handle : entry.Restored.Method.MethodHandle;
                if (handle.Equals(owner))
                {
                    last = i;
                    break;
                }
            }
            // Normal completion through finally already released its entry.
            if (last < 0)
                return;
            // Only a pending call in this method pays for a stack walk. A
            // recursive caller may still be suspended at the same call site.
            var method = active[last].Method;
            var trace = new System.Diagnostics.StackTrace(false);
            int occurrences = 0;
            for (int i = 0; i < trace.FrameCount; ++i)
                if (method.Equals(trace.GetFrame(i).GetMethod()))
                    ++occurrences;
            if (occurrences != 0)
            {
                for (int i = 0; i <= last; ++i)
                {
                    if (!method.Equals(active[i].Method) || --occurrences != 0)
                        continue;
                    active.RemoveRange(i, active.Count - i);
                    return;
                }
                return;
            }
            // A replay executes a DynamicMethod. Its captured entry still
            // carries the original method while the physical frame does not.
            active.RemoveRange(last, active.Count - last);
        }

        /// <summary>Release this call and any nested entries unwound by an exception.</summary>
        public static object[] Leave(int site)
        {
            if (active == null)
                return null;
            for (int i = active.Count - 1; i >= 0; --i)
            {
                if (active[i].Site != site)
                    continue;
                var writes = active[i].Writes;
                active.RemoveRange(i, active.Count - i);
                return writes;
            }
            return null;
        }

        /// <summary>Apply only an explicitly changed slot after the worker regains its permit.</summary>
        public static void Apply<T>(object[] writes, int field, ref T target)
        {
            var write = writes[field] as Write;
            if (write != null)
                target = (T)write.Value;
        }

        internal static Activation[] Snapshot(bool native)
        {
            if (active == null || active.Count == 0)
                return null;
            // If execution left the instrumented graph (for example through a
            // third-party virtual call), retain the real method list instead.
            if (!native && !sleepSites.Contains(active[active.Count - 1].Site))
                return null;
            return active.ToArray();
        }

        private static SavedTaskReference FindSource(Activation[] chain, int frame, int field)
        {
            if (chain[frame].Addresses == null)
                return null;
            var address = chain[frame].Addresses[field];
            if (address == IntPtr.Zero)
                return null;
            for (int i = frame - 1; i >= 0; --i)
            {
                var addresses = chain[i].Addresses;
                if (addresses == null)
                    continue;
                int index = Array.IndexOf(addresses, address);
                if (index >= 0)
                    return new SavedTaskReference(i, index);
            }
            return null;
        }

        internal static bool Describe(Activation[] chain, out SavedTaskFrame[] frames)
        {
            frames = new SavedTaskFrame[chain.Length];
            // An outer call outside the instrumented graph leaves only the inner part of the stack.
            bool complete = Simulation(chain[0].Method);
            for (int i = 0; i < frames.Length; ++i)
            {
                var entry = chain[i];
                var values = (object[])entry.Values.Clone();
                var restored = entry.Restored;
                uint word = 0;
                if (restored != null)
                    word = restored.Word;
                else
                {
                    var source = SavedTaskLayout.Find(entry.Method);
                    int ordinal;
                    int resume;
                    int depth;
                    if (source == null || !ordinals.TryGetValue(entry.Site, out ordinal)
                        || ordinal >= source.Body.Instructions.Count)
                        complete = false;
                    else
                    {
                        var site = source.Body.Instructions[ordinal];
                        var target = site.Operand as MethodReference;
                        try
                        {
                            var layout = MintLayout.Build(source);
                            if (target == null || !layout.TryGetReturn(site, out resume)
                                || !layout.TryGetDepth(site, out depth)
                                || depth != target.Parameters.Count + (target.HasThis ? 1 : 0)
                                    + (entry.Evaluation == null ? 0 : entry.Evaluation.Length))
                                complete = false;
                            else
                                word = (uint)resume;
                        }
                        catch (NotSupportedException) { complete = false; }
                    }
                    var types = TaskControlBridge.SlotTypes(entry.Method);
                    for (int field = 0; field < values.Length; ++field)
                    {
                        if (!types[field].IsByRef)
                            continue;
                        var root = FindSource(chain, i, field);
                        if (root != null && frames[root.Frame].Values[root.Field] is SavedTaskReference)
                            root = (SavedTaskReference)frames[root.Frame].Values[root.Field];
                        if (root == null)
                        {
                            complete = false;
                            continue;
                        }
                        frames[root.Frame].Values[root.Field] = values[field];
                        values[field] = root;
                    }
                }
                frames[i] = new SavedTaskFrame(entry.Method, word, entry.Receiver, values,
                    restored == null ? entry.Evaluation : restored.Evaluation)
                    { Template = restored == null ? null : restored.Template };
            }
            return complete;
        }

        internal static bool Replace(Activation[] chain, SavedTaskFrame[] frames, int frame, int field, object value)
        {
            if (value is SavedTaskReference)
                return ((SavedTaskReference)value).SameSlot(frames[frame].Values[field] as SavedTaskReference);
            frames[frame].Values[field] = value;
            chain[frame].Values[field] = value;
            // A forwarded ref aliases the same storage. Apply at the deepest active
            // alias so a later write by the callee survives its return to the owner.
            for (int i = frames.Length - 1; i >= frame; --i)
            {
                var entry = chain[i];
                for (int slot = 0; slot < entry.Values.Length; ++slot)
                {
                    var alias = frames[i].Values[slot] as SavedTaskReference;
                    if ((i != frame || slot != field) && (alias == null || alias.Frame != frame || alias.Field != field))
                        continue;
                    if (entry.Writes == null)
                        entry.Writes = new object[entry.Values.Length];
                    entry.Writes[slot] = new Write { Value = value };
                    if (entry.Restored == null)
                        entry.Values[slot] = value;
                    return true;
                }
            }
            return false;
        }
    }
}
