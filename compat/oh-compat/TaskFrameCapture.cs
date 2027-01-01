using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>
    /// The number of calls that were pending when a method began. A captured method and its restored
    /// copy keep it behind the locals of the script, so it is not a slot of the saved frame. The locals
    /// after it tell with a count of one that a finally block runs because its try block was left.
    /// </summary>
    public struct CaptureDepth
    {
        internal int Count;
    }

    /// <summary>Publishes managed values at calls that can suspend a simulation worker.</summary>
    public static class TaskFrameCapture
    {
        internal sealed class Activation
        {
            internal int Site;
            internal RuntimeMethodHandle Handle;
            internal RuntimeTypeHandle Owner;
            internal object Receiver;
            internal object[] Values;
            internal object[] Evaluation;
            internal IntPtr[] Addresses;
            internal object[] Writes;
            internal SavedTaskFrame Restored;
            // The call stands in a constructor or in a finally block, where the original lets nothing wait.
            internal bool RefusesWait;

            internal MethodBase Method
            {
                get { return Restored == null ? MethodBase.GetMethodFromHandle(Handle, Owner) : Restored.Method; }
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

        private static readonly Dictionary<Tuple<Guid, string>, Layout> layouts =
            new Dictionary<Tuple<Guid, string>, Layout>();
        private static readonly Dictionary<int, int> ordinals = new Dictionary<int, int>();
        private static readonly HashSet<int> sleepSites = new HashSet<int>();
        private static readonly HashSet<int> delegateSites = new HashSet<int>();
        // What can wait: methods, virtual calls by name, delegate types.
        private static readonly HashSet<string> waiting = new HashSet<string>(StringComparer.Ordinal);
        // The same with the queries and notifications that wait themselves or through each other. Only the calls
        // in the places that refuse a wait ask for them.
        private static readonly HashSet<string> reaching = new HashSet<string>(StringComparer.Ordinal);
        // From each of these to what waits when it does. Emptied with the input metadata.
        private static readonly Dictionary<string, HashSet<string>> callers =
            new Dictionary<string, HashSet<string>>(StringComparer.Ordinal);
        private static readonly HashSet<Guid> scanned = new HashSet<Guid>();
        private static readonly HashSet<Guid> capturedModules = new HashSet<Guid>();
        private static readonly Dictionary<OpCode, OpCode> wide = WideBranches();
        // Queries and notifications that most of the game calls. A few of their implementations can
        // reach a wait, and following them would put a capture into three times as many methods.
        // A stack that waits below one is refused by name.
        private static readonly System.Text.RegularExpressions.Regex quiet = new System.Text.RegularExpressions.Regex(
            @"^(get_\w+|Is[A-Z]\w*|Get|Get\w*Path|GetInteractionName|GetThumbnailKey|Test|CreateInstance\w*|Dispose|Destroy"
            + "|ImportContent|Init|CleanUp|Cleanup|Start|AddToWorld|RemoveFromWorld|AddComponent|AddInteraction|SetValue"
            + "|AddElement|AddElementPaused|RemoveElement|AddInternal|AddExitReason|SendEvent|PlayReaction|SwitchLight"
            + "|ToTooltipString|TriggerOnRemoveFromInventoryEvent)$");
        private static readonly Dictionary<string, MethodReference> helpers = new Dictionary<string, MethodReference>();
        private static ModuleDefinition helperModule;
        // A module names the same method at many calls, and building a name takes most of the search.
        private static readonly Dictionary<MethodReference, string[]> directNames =
            new Dictionary<MethodReference, string[]>();
        private static readonly Dictionary<MethodReference, string[]> dispatchedNames =
            new Dictionary<MethodReference, string[]>();
        private static int nextSite;
        private static int entered;
        // A restored delegate Invoke has no call site in the images.
        internal const int RestoredInvoke = -1;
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

        private static string DelegateName(MethodReference method)
        {
            return "d:" + method.DeclaringType.GetElementType().FullName;
        }

        private const string Quiet = "q:";

        // A direct call reaches the named method, and a virtual one any method with that name.
        private static string[] Names(MethodReference method, bool dispatched)
        {
            var known = dispatched ? dispatchedNames : directNames;
            string[] names;
            if (!known.TryGetValue(method, out names))
                known.Add(method, names = FindNames(method, dispatched));
            return names;
        }

        private static string[] FindNames(MethodReference method, bool dispatched)
        {
            if (Sleep(method))
                return new[] { "sleep" };
            string name = method.Name.Substring(method.Name.LastIndexOf('.') + 1);
            if (name == "ctor" || name == "cctor" || name == "RestoreSavedTaskContext")
                return new string[0];
            if (quiet.IsMatch(name) && !Gesture(method))
                return new[] { Quiet + name + "/" + method.Parameters.Count };
            string direct = method.DeclaringType.GetElementType().FullName + "::" + method.Name + "/"
                + method.Parameters.Count;
            if (!dispatched)
                return new[] { direct };
            string any = "v:" + name + "/" + method.Parameters.Count;
            return name == "Invoke" ? new[] { direct, any, DelegateName(method) } : new[] { direct, any };
        }

        // Any script assembly, of the game or of a mod, can hold a frame of a task that a save keeps. The two
        // exceptions belong to the interface. Following its waits by name would capture three times as many
        // methods, and a task that waits in a dialog is reported as not kept.
        private static bool Captured(ModuleDefinition module)
        {
            string name = module.Assembly.Name.Name;
            return name != "UI" && name != "Sims3Metadata" && !module.Assembly.Name.HasPublicKey
                && (module.Attributes & ModuleAttributes.StrongNameSigned) == 0;
        }

        private static IEnumerable<MethodDefinition> Bodies(ModuleDefinition module)
        {
            // The facade itself is the wait. Its caller is the saved leaf.
            return module.GetTypes().Where(type => type.FullName != "Sims3.SimIFace.Simulator")
                .SelectMany(type => type.Methods).Where(method => method.HasBody);
        }

        private static bool Calls(Instruction op)
        {
            return op.OpCode == OpCodes.Call || op.OpCode == OpCodes.Callvirt;
        }

        private static void Scan(ModuleDefinition module)
        {
            foreach (var method in Bodies(module))
            {
                var self = method.IsConstructor ? new string[0] : Names(method, method.IsVirtual);
                foreach (var op in method.Body.Instructions)
                {
                    var target = op.Operand as MethodReference;
                    if (target == null)
                        continue;
                    if (Calls(op) && self.Length != 0 && !StartsOnly(method, op))
                        foreach (string name in Names(target, op.OpCode == OpCodes.Callvirt))
                            Reach(name, self);
                    else if (op.OpCode == OpCodes.Newobj && op.Previous != null
                        && (op.Previous.OpCode == OpCodes.Ldftn || op.Previous.OpCode == OpCodes.Ldvirtftn))
                        foreach (string name in Names((MethodReference)op.Previous.Operand,
                            op.Previous.OpCode == OpCodes.Ldvirtftn))
                            Reach(name, new[] { DelegateName(target) });
                }
            }
        }

        private static void Reach(string from, string[] to)
        {
            HashSet<string> found;
            if (!callers.TryGetValue(from, out found))
                callers.Add(from, found = new HashSet<string>(StringComparer.Ordinal));
            found.UnionWith(to);
        }

        // A reaction that its caller can wait for: a gesture of the overlay, whose third argument says so, or a
        // reaction of a Sim, whose speed says so. No other method with this name waits.
        private static bool Gesture(MethodReference method)
        {
            return method.Name == "PlayReaction" && (method.Parameters.Any(Speed)
                || method.Parameters.Count > 2
                    && method.Parameters[2].ParameterType.MetadataType == MetadataType.Boolean);
        }

        private static bool Speed(ParameterDefinition parameter)
        {
            return parameter.ParameterType.FullName == "Sims3.Gameplay.ActorSystems.ReactionSpeed";
        }

        // Most callers do not wait. Following them by name would reach ToString, and with it the writer
        // of a save, which would then take three times as long. Only an argument written at the call counts.
        private static bool StartsOnly(MethodDefinition owner, Instruction op)
        {
            var target = (MethodReference)op.Operand;
            if (!Gesture(target))
                return false;
            if (!target.Parameters.Any(Speed))
                return target.Parameters.Count == 3 && op.Previous.OpCode == OpCodes.Ldc_I4_0;
            int? speed = Speed(target.Parameters.Last()) ? Constant(op.Previous) : null;
            // ImmediateWithoutOverlay runs the reaction inside the caller. The other speeds queue it or only
            // start a gesture. After a choice between two speeds the one before the call is not the only one.
            return speed.HasValue && (speed.Value & 2) == 0 && !owner.Body.Instructions.Any(from => from.Operand == op
                || from.Operand is Instruction[] && ((Instruction[])from.Operand).Contains(op));
        }

        private static int? Constant(Instruction op)
        {
            if (op.OpCode.Code >= Code.Ldc_I4_M1 && op.OpCode.Code <= Code.Ldc_I4_8)
                return op.OpCode.Code - Code.Ldc_I4_0;
            return op.OpCode == OpCodes.Ldc_I4_S ? (sbyte)op.Operand
                : op.OpCode == OpCodes.Ldc_I4 ? (int)op.Operand : (int?)null;
        }

        // Walk back from every sleep to the calls that can reach it. An implementation may come in
        // a later image than its caller, so this covers all of them before the first is rewritten.
        private static void FindWaits(IEnumerable<ModuleDefinition> modules)
        {
            bool found = false;
            foreach (var module in modules.Where(Captured))
                if (scanned.Add(module.Mvid))
                {
                    try
                    {
                        Scan(module);
                    }
                    catch (Exception error)
                    {
                        AssemblyRewriter.KeepUnread(module, error);
                    }
                    found = true;
                }
            if (!found)
                return;
            Follow(waiting, false);
            Follow(reaching, true);
        }

        // Beyond a quiet name only quiet names follow, or most of the game would seem to wait.
        private static void Follow(HashSet<string> found, bool quietToo)
        {
            Func<string, bool> isQuiet = name => name.StartsWith(Quiet, StringComparison.Ordinal);
            var next = new Queue<string>(new[] { "sleep", "v:Simulate/0" });
            found.UnionWith(next);
            var seen = new HashSet<string>(next, StringComparer.Ordinal);
            while (next.Count != 0)
            {
                HashSet<string> reached;
                string wait = next.Dequeue();
                bool only = isQuiet(wait);
                if (callers.TryGetValue(wait, out reached))
                    foreach (string name in reached.Where(name =>
                        (isQuiet(name) ? quietToo : !only) && seen.Add(name)))
                    {
                        found.Add(name);
                        next.Enqueue(name);
                    }
            }
        }

        // Every foreach disposes its enumerator in a finally block, and none of them waits.
        private static bool OfFramework(MethodDefinition owner, Instruction call)
        {
            var target = (MethodReference)call.Operand;
            var type = target.Name != "Dispose" || call.Previous == null ? target.DeclaringType
                : call.Previous.OpCode == OpCodes.Constrained ? (TypeReference)call.Previous.Operand
                : OperandTypeOf(owner, call.Previous) ?? target.DeclaringType;
            return type.Namespace == "System" || type.GetElementType().FullName.StartsWith("System.", StringComparison.Ordinal);
        }

        // The image that is loaded keeps its own code, so no offset map may stay for it.
        internal static void Forget(Guid module)
        {
            capturedModules.Remove(module);
            foreach (var key in layouts.Keys.Where(key => key.Item1 == module).ToArray())
                layouts.Remove(key);
        }

        internal static void ClearCalls()
        {
            callers.Clear();
            directNames.Clear();
            dispatchedNames.Clear();
        }

        // The sites are compiled into the images, so their tables are only valid with the same images.
        internal static void WriteState(BinaryWriter output)
        {
            output.Write(nextSite);
            output.Write(capturedModules.Count);
            foreach (var module in capturedModules)
                output.Write(module.ToString("N"));
            WriteAll(output, sleepSites.ToArray());
            WriteAll(output, delegateSites.ToArray());
            WriteAll(output, ordinals.Keys.ToArray());
            WriteAll(output, ordinals.Values.ToArray());
            output.Write(layouts.Count);
            foreach (var pair in layouts)
            {
                output.Write(pair.Key.Item1.ToString("N"));
                output.Write(pair.Key.Item2);
                output.Write(pair.Value.Checksum.HasValue);
                output.Write(pair.Value.Checksum.GetValueOrDefault());
                WriteAll(output, pair.Value.Calls);
                WriteAll(output, pair.Value.Loaded);
            }
        }

        // Reads everything before it changes anything.
        internal static bool TryReadState(BinaryReader input)
        {
            if (nextSite != 0 || layouts.Count != 0)
                return false;
            int sites = input.ReadInt32();
            var modules = new Guid[input.ReadInt32()];
            for (int i = 0; i < modules.Length; ++i)
                modules[i] = new Guid(input.ReadString());
            int[] sleeps = ReadAll(input), delegates = ReadAll(input), keys = ReadAll(input), places = ReadAll(input);
            if (keys.Length != places.Length)
                return false;
            var read = new KeyValuePair<Tuple<Guid, string>, Layout>[input.ReadInt32()];
            for (int i = 0; i < read.Length; ++i)
            {
                var key = Tuple.Create(new Guid(input.ReadString()), input.ReadString());
                bool known = input.ReadBoolean();
                uint checksum = input.ReadUInt32();
                read[i] = new KeyValuePair<Tuple<Guid, string>, Layout>(key, new Layout
                {
                    Checksum = known ? checksum : (uint?)null, Calls = ReadAll(input), Loaded = ReadAll(input)
                });
            }
            if (input.BaseStream.Position != input.BaseStream.Length)
                return false;
            nextSite = sites;
            capturedModules.UnionWith(modules);
            sleepSites.UnionWith(sleeps);
            delegateSites.UnionWith(delegates);
            for (int i = 0; i < keys.Length; ++i)
                ordinals.Add(keys[i], places[i]);
            foreach (var pair in read)
                layouts.Add(pair.Key, pair.Value);
            return true;
        }

        private static void WriteAll(BinaryWriter output, int[] values)
        {
            var bytes = new byte[values.Length * sizeof(int)];
            Buffer.BlockCopy(values, 0, bytes, 0, bytes.Length);
            output.Write(values.Length);
            output.Write(bytes);
        }

        private static int[] ReadAll(BinaryReader input)
        {
            var values = new int[input.ReadInt32()];
            var bytes = input.ReadBytes(values.Length * sizeof(int));
            if (bytes.Length != values.Length * sizeof(int))
                throw new EndOfStreamException();
            Buffer.BlockCopy(bytes, 0, values, 0, bytes.Length);
            return values;
        }

        internal static bool Rewrite(ModuleDefinition module, byte[] image, IEnumerable<ModuleDefinition> inputs)
        {
            if (!Captured(module))
                return false;
            FindWaits(inputs.Concat(new[] { module }));
            if (AssemblyRewriter.IsUnread(module))
                return false;
            bool changed = false;
            foreach (var method in Bodies(module))
            {
                var calls = new HashSet<Instruction>(method.Body.Instructions.Where(op =>
                {
                    if (!Calls(op) || StartsOnly(method, op))
                        return false;
                    var names = Names((MethodReference)op.Operand, op.OpCode == OpCodes.Callvirt);
                    return !method.IsConstructor && names.Any(waiting.Contains)
                        || (method.IsConstructor || Finals(method.Body, op).Any()) && names.Any(reaching.Contains)
                            && !OfFramework(method, op);
                }));
                if (calls.Count != 0)
                    changed |= Instrument(method, calls, image);
            }
            helpers.Clear();
            directNames.Clear();
            dispatchedNames.Clear();
            helperModule = null;
            return changed;
        }

        // The finally blocks that an instruction stands in.
        private static IEnumerable<ExceptionHandler> Finals(Mono.Cecil.Cil.MethodBody body, Instruction op)
        {
            return body.ExceptionHandlers.Where(handler => handler.HandlerType == ExceptionHandlerType.Finally
                && Within(op, handler.HandlerStart, handler.HandlerEnd));
        }

        // The offsets are those of the input image.
        private static bool Within(Instruction op, Instruction start, Instruction end)
        {
            return op.Offset >= start.Offset && (end == null || op.Offset < end.Offset);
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
                    || (Head(call) != call && Head(call).OpCode != OpCodes.Constrained))
                    continue;
                int site = ++nextSite;
                layout.Calls[i] = site;
                ordinals.Add(site, i);
                if (Sleep((MethodReference)call.Operand))
                    sleepSites.Add(site);
                // The runtime supplies the body of a delegate Invoke. Its frame is made from the call's operands.
                var target = (MethodReference)call.Operand;
                bool invoke = target.Name == "Invoke" && waiting.Contains(DelegateName(target));
                if (invoke)
                    delegateSites.Add(site);
                captures.Add(site, OperandSources(call, boundaries, invoke));
            }
            // Collect the additions and place them in one pass. A long method has thousands of them,
            // and every insertion into the body moves all instructions behind it.
            var before = new Dictionary<Instruction, List<Instruction>>();
            var after = new Dictionary<Instruction, List<Instruction>>();
            foreach (var pair in captures)
                CaptureOperands(method, pair.Key, pair.Value, after);
            if (captures.Count == 0)
                return false;
            var depth = new VariableDefinition(method.Module.ImportReference(typeof(CaptureDepth)));
            body.Variables.Add(depth);
            var left = new Dictionary<ExceptionHandler, VariableDefinition>();
            foreach (var pair in captures)
            {
                var call = original[ordinals[pair.Key]];
                var refusing = new List<Instruction>();
                if (method.IsConstructor)
                    refusing.Add(Instruction.Create(OpCodes.Call, Helper(method.Module, "Left")));
                foreach (var final in Finals(body, call))
                {
                    VariableDefinition flag;
                    if (!left.TryGetValue(final, out flag))
                    {
                        left.Add(final, flag = new VariableDefinition(depth.VariableType));
                        body.Variables.Add(flag);
                    }
                    refusing.Add(Instruction.Create(OpCodes.Ldloc, flag));
                }
                targets.Add(Head(call), InstrumentCall(method, slots, depth, call, pair.Key, refusing, before, after));
            }
            // A throw bypasses the normal Leave after the call, here or below a call that is not followed.
            // The exception object, when present, stays below the helper argument.
            foreach (var handler in body.ExceptionHandlers)
            {
                var load = Instruction.Create(OpCodes.Ldloc, depth);
                Lead(before, handler.HandlerStart, new List<Instruction>
                    { load, Instruction.Create(OpCodes.Call, Helper(method.Module, "Unwind")) });
                targets[handler.HandlerStart] = load;
            }
            // The original marks a finally block that a leave runs, and not the last one that an exception runs.
            foreach (var pair in left)
            {
                var final = pair.Key;
                var clear = Instruction.Create(OpCodes.Ldloca, pair.Value);
                Lead(before, final.TryStart, new List<Instruction>
                    { clear, Instruction.Create(OpCodes.Initobj, pair.Value.VariableType) });
                targets[final.TryStart] = clear;
                foreach (var leave in original.Where(op => (op.OpCode == OpCodes.Leave || op.OpCode == OpCodes.Leave_S)
                    && Within(op, final.TryStart, final.TryEnd)
                    && !Within((Instruction)op.Operand, final.TryStart, final.TryEnd)))
                {
                    var set = Instruction.Create(OpCodes.Call, Helper(method.Module, "Left"));
                    Lead(before, leave, new List<Instruction> { set, Instruction.Create(OpCodes.Stloc, pair.Value) });
                    targets[leave] = set;
                }
            }
            body.Instructions.Clear();
            // No branch leads here, so a loop to the first instruction keeps the depth.
            body.Instructions.Add(Instruction.Create(OpCodes.Call, Helper(method.Module, "Depth")));
            body.Instructions.Add(Instruction.Create(OpCodes.Stloc, depth));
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

        // A call on a type parameter begins at its prefix. Nothing can stand between the two.
        private static Instruction Head(Instruction call)
        {
            while (call.Previous != null && call.Previous.OpCode.OpCodeType == OpCodeType.Prefix)
                call = call.Previous;
            return call;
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
        // With arguments, the operands of the call itself follow them.
        private static List<Instruction> OperandSources(Instruction call, HashSet<Instruction> boundaries, bool arguments)
        {
            var target = (MethodReference)call.Operand;
            int needed = arguments ? 0 : target.Parameters.Count + (target.HasThis ? 1 : 0);
            var results = new List<Instruction>();
            for (var next = Head(call); next.Previous != null && !boundaries.Contains(next); next = next.Previous)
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
                il.Add(Int(site));
                il.Add(Int(i));
                il.Add(Instruction.Create(OpCodes.Call, remember));
                Lead(after, sources[i], il);
            }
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

        private static Instruction Int(int value)
        {
            return value >= sbyte.MinValue && value <= sbyte.MaxValue
                ? Instruction.Create(OpCodes.Ldc_I4_S, (sbyte)value) : Instruction.Create(OpCodes.Ldc_I4, value);
        }

        // Inside a generic type or method a token names the running instantiation.
        private static TypeReference SelfType(MethodDefinition method)
        {
            var type = method.DeclaringType;
            if (!type.HasGenericParameters)
                return type;
            var instance = new GenericInstanceType(type);
            foreach (var parameter in type.GenericParameters)
                instance.GenericArguments.Add(parameter);
            return instance;
        }

        private static MethodReference Self(MethodDefinition method)
        {
            MethodReference self = method;
            if (method.DeclaringType.HasGenericParameters)
            {
                self = new MethodReference(method.Name, method.ReturnType, SelfType(method))
                {
                    HasThis = method.HasThis, ExplicitThis = method.ExplicitThis, CallingConvention = method.CallingConvention
                };
                foreach (var parameter in method.Parameters)
                    self.Parameters.Add(new ParameterDefinition(parameter.ParameterType));
                foreach (var parameter in method.GenericParameters)
                    self.GenericParameters.Add(new GenericParameter(parameter.Name, self));
            }
            if (!method.HasGenericParameters)
                return self;
            var instance = new GenericInstanceMethod(self);
            foreach (var parameter in method.GenericParameters)
                instance.GenericArguments.Add(parameter);
            return instance;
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
            VariableDefinition depth, Instruction call, int site, List<Instruction> refusing,
            Dictionary<Instruction, List<Instruction>> before, Dictionary<Instruction, List<Instruction>> after)
        {
            var module = method.Module;
            var il = new List<Instruction>();
            var start = Int(site);
            il.Add(start);
            il.Add(Instruction.Create(OpCodes.Ldtoken, Self(method)));
            il.Add(Instruction.Create(OpCodes.Ldtoken, SelfType(method)));
            il.Add(Instruction.Create(method.IsStatic ? OpCodes.Ldnull : OpCodes.Ldarg_0));
            il.Add(Int(slots.Length));
            il.Add(Instruction.Create(OpCodes.Newarr, module.TypeSystem.Object));
            for (int i = 0; i < slots.Length; ++i)
            {
                var type = slots[i];
                il.Add(Instruction.Create(OpCodes.Dup));
                il.Add(Int(i));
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
                il.Add(Int(slots.Length));
                il.Add(Instruction.Create(OpCodes.Newarr, module.TypeSystem.IntPtr));
                for (int i = 0; i < slots.Length; ++i)
                {
                    il.Add(Instruction.Create(OpCodes.Dup));
                    il.Add(Int(i));
                    il.Add(Load(method, i, !slots[i].IsByReference));
                    il.Add(Instruction.Create(OpCodes.Conv_I));
                    il.Add(Instruction.Create(OpCodes.Stelem_I));
                }
            }
            else
                il.Add(Instruction.Create(OpCodes.Ldnull));
            il.Add(Instruction.Create(OpCodes.Ldloc, depth));
            il.Add(Instruction.Create(OpCodes.Call, Helper(module, "Enter")));
            foreach (var load in refusing)
            {
                il.Add(load);
                il.Add(Instruction.Create(OpCodes.Call, Helper(module, "Refuse")));
            }

            // The pending call's return value stays beneath the write-back arguments.
            Lead(before, Head(call), il);
            il = new List<Instruction>();
            var done = Instruction.Create(OpCodes.Pop);
            il.Add(Instruction.Create(OpCodes.Ldloc, depth));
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
                    il.Add(Int(i));
                    il.Add(Load(method, i, !type.IsByReference));
                    il.Add(Instruction.Create(OpCodes.Call, apply));
                }
            }
            il.Add(done);
            Lead(after, call, il);
            return start;
        }

        /// <summary>The number of captured calls since the last question.</summary>
        internal static int TakeEntered()
        {
            return System.Threading.Interlocked.Exchange(ref entered, 0);
        }

        /// <summary>Enter a call that can suspend the current managed worker.</summary>
        public static void Enter(int site, RuntimeMethodHandle method, RuntimeTypeHandle owner, object receiver,
            object[] values, IntPtr[] addresses, CaptureDepth depth)
        {
            if (active == null)
                active = new List<Activation>();
            // A method has one pending call. More is left from an exception caught below it.
            Unwind(depth);
            // One worker runs at a time. A lost count between threads does not matter to a profile.
            ++entered;
            List<object> evaluation;
            object[] collected = null;
            if (operands != null && operands.TryGetValue(site, out evaluation))
            {
                collected = evaluation.ToArray();
                operands.Remove(site);
            }
            active.Add(new Activation { Site = site, Handle = method, Owner = owner,
                Receiver = receiver, Values = values, Addresses = addresses, Evaluation = collected });
        }

        /// <summary>The mark of a finally block that runs because its try block was left.</summary>
        public static CaptureDepth Left()
        {
            return new CaptureDepth { Count = 1 };
        }

        /// <summary>Lets nothing wait below the call that was entered last, if the mark is set.</summary>
        public static void Refuse(CaptureDepth left)
        {
            active[active.Count - 1].RefusesWait |= left.Count != 0;
        }

        /// <summary>Whether a constructor or a finally block is among the pending calls.</summary>
        internal static bool RefusesWait()
        {
            if (active != null)
                foreach (var entry in active)
                    if (entry.RefusesWait)
                        return true;
            return false;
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

        /// <summary>The pending calls below a method, taken when it begins.</summary>
        public static CaptureDepth Depth()
        {
            return new CaptureDepth { Count = active == null ? 0 : active.Count };
        }

        /// <summary>Drop calls abandoned by a catch, fault or finally handler.</summary>
        public static void Unwind(CaptureDepth depth)
        {
            // Normal completion through finally already released its entry.
            if (active != null && active.Count > depth.Count)
                active.RemoveRange(depth.Count, active.Count - depth.Count);
        }

        /// <summary>Release this call and any nested entries unwound by an exception.</summary>
        public static object[] Leave(CaptureDepth depth)
        {
            if (active == null || active.Count <= depth.Count)
                return null;
            var writes = active[depth.Count].Writes;
            Unwind(depth);
            return writes;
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

        // The evaluation stack has only Int32 and Int64 for all integers, characters, truth values and
        // enumerations. A parameter takes the low bits, as the call itself does.
        private static object Fit(object value, Type type)
        {
            if (value == null || value.GetType() == type || !Integer(type) || !Integer(value.GetType()))
                return value;
            if (type.IsEnum)
                return Enum.ToObject(type, Fit(value, Enum.GetUnderlyingType(type)));
            unchecked
            {
                long bits = Type.GetTypeCode(value.GetType()) == TypeCode.UInt64
                    ? (long)Convert.ToUInt64(value) : Convert.ToInt64(value);
                switch (Type.GetTypeCode(type))
                {
                    case TypeCode.Boolean: return bits != 0;
                    case TypeCode.Char: return (char)bits;
                    case TypeCode.SByte: return (sbyte)bits;
                    case TypeCode.Byte: return (byte)bits;
                    case TypeCode.Int16: return (short)bits;
                    case TypeCode.UInt16: return (ushort)bits;
                    case TypeCode.Int32: return (int)bits;
                    case TypeCode.UInt32: return (uint)bits;
                    case TypeCode.Int64: return bits;
                    default: return (ulong)bits;
                }
            }
        }

        private static bool Integer(Type type)
        {
            var code = Type.GetTypeCode(type);
            return code >= TypeCode.Boolean && code <= TypeCode.UInt64;
        }

        // A caller that enters the only target of a delegate. Its count and index have no meaning
        // for a single target, and a save does not keep them.
        private static SavedTaskFrame InvokeFrame(Delegate handler, object[] arguments)
        {
            var method = handler.GetType().GetMethod("Invoke");
            var parameters = method.GetParameters();
            var values = new object[parameters.Length + 5];
            for (int i = 0; i < parameters.Length; ++i)
                values[i] = Fit(arguments[i], parameters[i].ParameterType);
            values[parameters.Length] = IntPtr.Zero;
            values[parameters.Length + 1] = IntPtr.Zero;
            values[parameters.Length + 2] = handler;
            values[parameters.Length + 4] = handler.Target;
            return new SavedTaskFrame(method, 0, handler, values, null);
        }

        /// <summary>Turns activations into saved frames. An owner is the activation of a frame, or -1.</summary>
        internal static bool Describe(Activation[] chain, out SavedTaskFrame[] frames, out int[] owners, out string reason)
        {
            var result = new List<SavedTaskFrame>();
            var origin = new List<int>();
            var positions = new int[chain.Length];
            reason = Simulation(chain[0].Method) ? null : "the stack starts below a call that is not followed";
            for (int i = 0; i < chain.Length; ++i)
            {
                var entry = chain[i];
                var values = (object[])entry.Values.Clone();
                var restored = entry.Restored;
                var evaluation = restored == null ? entry.Evaluation : restored.Evaluation;
                SavedTaskFrame invoke = null;
                uint word = 0;
                positions[i] = result.Count;
                if (restored != null)
                    word = restored.Word;
                else
                {
                    var source = SavedTaskLayout.Find(entry.Method);
                    int ordinal;
                    int resume = 0;
                    int depth;
                    string fault = null;
                    if (source == null || !ordinals.TryGetValue(entry.Site, out ordinal)
                        || ordinal >= source.Body.Instructions.Count)
                        fault = "no original body";
                    else
                    {
                        var site = source.Body.Instructions[ordinal];
                        var target = site.Operand as MethodReference;
                        try
                        {
                            var layout = MintLayout.Build(source);
                            bool known = target != null && layout.TryGetReturn(site, out resume);
                            word = known ? (uint)resume : 0;
                            int arguments = target == null ? 0 : target.Parameters.Count + (target.HasThis ? 1 : 0);
                            int kept = evaluation == null ? 0 : evaluation.Length;
                            if (!known || !layout.TryGetDepth(site, out depth))
                                fault = "no saved position for the call";
                            else if (delegateSites.Contains(entry.Site) ? kept != depth : depth != arguments + kept)
                                fault = "unknown operands of the call";
                            else if (delegateSites.Contains(entry.Site) && i + 1 < chain.Length)
                            {
                                var handler = evaluation[depth - arguments] as Delegate;
                                if (handler == null)
                                    fault = "no delegate";
                                else
                                    invoke = InvokeFrame(handler, evaluation.Skip(depth - arguments + 1).ToArray());
                                evaluation = evaluation.Take(depth - arguments).ToArray();
                            }
                        }
                        catch (NotSupportedException error) { fault = error.Message; }
                    }
                    var types = TaskControlBridge.SlotTypes(entry.Method);
                    for (int field = 0; field < values.Length; ++field)
                    {
                        if (!types[field].IsByRef)
                            continue;
                        var root = FindSource(chain, i, field);
                        if (root == null)
                        {
                            fault = "a reference without a source";
                            continue;
                        }
                        root = new SavedTaskReference(positions[root.Frame], root.Field);
                        root = result[root.Frame].Values[root.Field] as SavedTaskReference ?? root;
                        result[root.Frame].Values[root.Field] = values[field];
                        values[field] = root;
                    }
                    if (fault != null && reason == null)
                        reason = entry.Method.DeclaringType.FullName + "." + entry.Method.Name + ": " + fault;
                }
                result.Add(new SavedTaskFrame(entry.Method, word, entry.Receiver, values, evaluation)
                    { Template = restored == null ? null : restored.Template });
                origin.Add(i);
                if (invoke != null)
                {
                    result.Add(invoke);
                    origin.Add(-1);
                }
            }
            frames = result.ToArray();
            owners = origin.ToArray();
            return reason == null;
        }

        internal static bool Replace(Activation[] chain, int[] owners, SavedTaskFrame[] frames, int frame, int field,
            object value)
        {
            if (owners[frame] < 0)
                return false;
            if (value is SavedTaskReference)
                return ((SavedTaskReference)value).SameSlot(frames[frame].Values[field] as SavedTaskReference);
            frames[frame].Values[field] = value;
            chain[owners[frame]].Values[field] = value;
            // A forwarded ref aliases the same storage. Apply at the deepest active
            // alias so a later write by the callee survives its return to the owner.
            for (int i = frames.Length - 1; i >= frame; --i)
            {
                if (owners[i] < 0)
                    continue;
                var entry = chain[owners[i]];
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
