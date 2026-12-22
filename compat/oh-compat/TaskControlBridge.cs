using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Keeps managed frame contents rooted while the scheduler owns their permit.</summary>
    public static class TaskControlBridge
    {
        private enum Operation : uint
        {
            Get = 1, Methods, Set, GetValue, SetValue, Resolve, Link, Checksum, Capture, Resume,
            ChecksumHandle, CapturedCalls
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr Dispatch(Operation operation, ulong id, IntPtr a, IntPtr b, int ticks, uint native);
        private static readonly Dispatch dispatch = Invoke;
        private static readonly IntPtr yes = new IntPtr(1);
        private static readonly ICustomMarshaler opaque = OpaqueReferenceMarshaler.GetInstance(string.Empty);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_task_set_control", ExactSpelling = true)]
        private static extern int SetControl(IntPtr callback);

        internal static int Register()
        {
            return SetControl(Marshal.GetFunctionPointerForDelegate(dispatch));
        }

        private sealed class Input
        {
            public object mTaskContext;
            public object[][] mFieldData;
            public object mNativeYieldingCall = null;
        }

        // The frame array survives boxing TaskContext. It ties its exact field table to
        // the subsequent native set, including a restore before a worker's first permit.
        private static readonly ConditionalWeakTable<Array, object> inputs = new ConditionalWeakTable<Array, object>();
        private static readonly Dictionary<ulong, Snapshot> live = new Dictionary<ulong, Snapshot>();
        [ThreadStatic] private static Delegate waitHandler;
        [ThreadStatic] private static string waitImport;

        internal static int Wait(Delegate callback, string import, Func<int> operation)
        {
            var previous = waitHandler;
            string previousImport = waitImport;
            waitHandler = callback;
            waitImport = import;
            try { return operation(); }
            finally { waitHandler = previous; waitImport = previousImport; }
        }

        private sealed class Snapshot
        {
            internal SavedTaskFrame[] Frames;
            internal TaskFrameCapture.Activation[] Active;
            internal int[] Owners;
            internal bool Complete;
            internal string Reason;
            internal Delegate Callback;
            internal RuntimeMethodHandle Yielded;
        }

        /// <summary>Associate the loader's patched fields with its next SetTaskContext.</summary>
        public static void StageRestore(object saved)
        {
            var context = BootTrace.ReadField(saved, "mTaskContext");
            var frames = BootTrace.ReadField(context, "mFrames") as Array;
            if (frames == null)
                return;
            inputs.Remove(frames);
            inputs.Add(frames, saved);
        }

        private static IntPtr Invoke(Operation op, ulong id, IntPtr a, IntPtr b, int ticks, uint native)
        {
            try
            {
                if (op == Operation.CapturedCalls)
                    return new IntPtr(TaskFrameCapture.TakeEntered());
                if (op == Operation.Checksum || op == Operation.ChecksumHandle)
                {
                    var method = op == Operation.ChecksumHandle
                        ? OriginalScriptImports.ResolveMethod(a)
                        : SavedTaskResume.ResolveMethod(opaque.MarshalNativeToManaged(a), null);
                    uint checksum;
                    if (!AssemblyRewriter.TryGetSavedMethodChecksum(method, out checksum))
                        return IntPtr.Zero;
                    Marshal.WriteInt32(b, unchecked((int)checksum));
                    return yes;
                }
                if (op == Operation.Set)
                    return Install(id, opaque.MarshalNativeToManaged(a)) ? yes : IntPtr.Zero;
                if (op == Operation.Capture)
                {
                    var snapshot = Capture(native != 0);
                    if (snapshot == null)
                        return IntPtr.Zero;
                    if (native != 0)
                    {
                        snapshot.Callback = a == IntPtr.Zero ? waitHandler : (Delegate)Marshal.GetObjectForIUnknown(a);
                        var trace = new StackTrace(false);
                        for (int index = 0; index < trace.FrameCount; ++index)
                        {
                            var method = trace.GetFrame(index).GetMethod();
                            var type = method == null ? null : method.DeclaringType;
                            if (type == null || type.Assembly == typeof(ManagedTaskBridge).Assembly)
                                continue;
                            if (waitImport != null && type.Assembly.GetName().Name == "ScriptCore")
                                method = type.GetMethod(waitImport, BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
                            if (method != null && method.IsDefined(typeof(DllImportAttribute), false))
                            {
                                snapshot.Yielded = method.MethodHandle;
                                break;
                            }
                        }
                    }
                    lock (live)
                        live[id] = snapshot;
                    return yes;
                }
                if (op == Operation.Resume)
                {
                    lock (live)
                        live.Remove(id);
                    return yes;
                }
                var state = Inspect(id);
                if (op == Operation.Get || op == Operation.Methods)
                {
                    if (state == null)
                        return native == 0 ? yes : IntPtr.Zero;
                    return Export(id, state, opaque.MarshalNativeToManaged(a), op == Operation.Methods, ticks, native)
                        ? yes : IntPtr.Zero;
                }
                return state == null ? IntPtr.Zero : SlotOperation(op, id, state, a, b);
            }
            catch (Exception error)
            {
                // Never unwind a managed exception through a reverse P/Invoke.
                Console.Error.WriteLine("TaskControl " + op + " failed for " + id.ToString("X16")
                    + ": " + error.GetType().Name);
                return IntPtr.Zero;
            }
        }

        private static Snapshot Inspect(ulong id)
        {
            var frames = SavedTaskResume.Snapshot(id);
            if (frames != null)
                return new Snapshot { Frames = frames, Complete = true };
            lock (live)
            {
                Snapshot snapshot;
                if (!live.TryGetValue(id, out snapshot))
                    return null;
                if (snapshot.Frames == null)
                    snapshot.Complete = TaskFrameCapture.Describe(snapshot.Active, out snapshot.Frames,
                        out snapshot.Owners, out snapshot.Reason);
                return snapshot;
            }
        }

        private static Snapshot Capture(bool native)
        {
            var active = TaskFrameCapture.Snapshot(native);
            if (active != null)
                return new Snapshot { Active = active };
            var trace = new StackTrace(false);
            var frames = new List<SavedTaskFrame>();
            for (int index = trace.FrameCount - 1; index >= 0; --index)
            {
                var site = trace.GetFrame(index);
                var method = site.GetMethod();
                if (method == null || method.DeclaringType == null)
                    continue;
                var assembly = method.DeclaringType.Assembly;
                if (assembly == typeof(ManagedTaskBridge).Assembly || assembly == typeof(object).Assembly)
                    continue;
                string owner = method.DeclaringType.FullName;
                if (owner == "Sims3.SimIFace.Simulator" && method.Name == "Sleep")
                    break;
                if (owner == "ScriptCore.Simulator" && method.Name == "Sleep")
                    break;
                if (method.IsDefined(typeof(DllImportAttribute), false))
                    break;
                frames.Add(new SavedTaskFrame(method, 0, null, null, null));
            }
            return frames.Count == 0 ? null : new Snapshot { Frames = frames.ToArray() };
        }

        internal static Type[] SlotTypes(MethodBase method)
        {
            if (SavedTaskLayout.IsDelegateInvoke(method))
                return method.GetParameters().Select(parameter => parameter.ParameterType)
                    .Concat(SavedTaskLayout.DelegateLocals()).ToArray();
            var body = method.GetMethodBody();
            if (body == null)
                return null;
            return method.GetParameters().Select(parameter => parameter.ParameterType)
                .Concat(body.LocalVariables.OrderBy(local => local.LocalIndex).Select(local => local.LocalType)
                    .Where(type => type != typeof(CaptureDepth))).ToArray();
        }

        private static bool Install(ulong id, object context)
        {
            if (context == null)
                return false;
            var frames = BootTrace.ReadField(context, "mFrames") as Array;
            if (frames == null || frames.Length == 0 || frames.Rank != 1)
                return false;
            object source;
            if (inputs.TryGetValue(frames, out source))
            {
                inputs.Remove(frames);
                var input = source as Input;
                if (input != null)
                    input.mTaskContext = context;
                return SavedTaskResume.TryRestore(source, id);
            }

            // Direct callers supply the frame descriptors first, then fill the slots.
            var data = new object[frames.Length][];
            for (int i = 0; i < frames.Length; ++i)
            {
                object frame = frames.GetValue(i);
                var method = SavedTaskResume.ResolveMethod(BootTrace.ReadField(frame, "mMethodHandle"),
                    BootTrace.ReadField(frame, "mThisObj"));
                var types = method == null ? null : SlotTypes(method);
                if (types == null)
                    return false;
                data[i] = new object[types.Length];
            }
            return SavedTaskResume.TryRestore(new Input { mTaskContext = context, mFieldData = data }, id);
        }

        private const BindingFlags Instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        private static FieldInfo Field(Type type, string name)
        {
            var field = type.GetField(name, Instance);
            if (field == null)
                throw new MissingFieldException(type.FullName, name);
            return field;
        }

        private static void Put(object target, string name, object value)
        {
            Field(target.GetType(), name).SetValue(target, value);
        }

        private static object[] ExportValues(object[] values, Type referenceType)
        {
            var copy = (object[])values.Clone();
            for (int i = 0; i < copy.Length; ++i)
            {
                var reference = copy[i] as SavedTaskReference;
                if (reference == null)
                    continue;
                object slot = Activator.CreateInstance(referenceType);
                Put(slot, "mFrameIndex", reference.Frame);
                Put(slot, "mFieldIndex", reference.Field);
                copy[i] = slot;
            }
            return copy;
        }

        private static int notKept;

        /// <summary>How many stacks no save of this process could keep.</summary>
        internal static int NotKept
        {
            get { return Volatile.Read(ref notKept); }
        }

        private static bool Refuse(ulong id, Snapshot snapshot, string reason)
        {
            NotKeep(id, snapshot, reason);
            return false;
        }

        private static void NotKeep(ulong id, Snapshot snapshot, string reason)
        {
            var leaf = snapshot.Frames[snapshot.Frames.Length - 1].Method;
            Interlocked.Increment(ref notKept);
            Console.Error.WriteLine("SAVED_TASK_NOT_KEPT object " + id.ToString("X16") + ", waits in "
                + leaf.DeclaringType.FullName + "." + leaf.Name + ": " + reason);
        }

        private static bool Export(ulong id, Snapshot snapshot, object context, bool methodsOnly, int ticks, uint native)
        {
            if (context == null)
                return false;
            bool named = false;
            if (!methodsOnly)
            {
                string reason = snapshot.Complete ? null : snapshot.Reason ?? "a wait below a call that is not followed";
                if (reason == null && native == 0 && snapshot.Active != null)
                    SavedTaskStack.CanResume(snapshot.Frames, out reason);
                if (reason != null)
                    return Refuse(id, snapshot, reason);
                // The save code asks for the context first and then drops it without a message.
                named = native != 0;
                if (named)
                    NotKeep(id, snapshot, "a wait inside a native call");
            }
            var frameType = Field(context.GetType(), "mFrames").FieldType.GetElementType();
            var fieldType = Field(frameType, "mFields").FieldType.GetElementType();
            var referenceType = frameType.Assembly.GetType("ScriptCore.TaskFieldReference");
            var frames = Array.CreateInstance(frameType, snapshot.Frames.Length);
            var data = methodsOnly ? null : new object[frames.Length][];
            for (int i = 0; i < frames.Length; ++i)
            {
                var source = snapshot.Frames[i];
                // Retain the original translator's auxiliary offsets for imported frames.
                object frame = source.Template != null && source.Template.GetType() == frameType && frameType.IsValueType
                    ? RuntimeHelpers.GetObjectValue(source.Template) : Activator.CreateInstance(frameType);
                Put(frame, "mMethodHandle", SavedTaskResume.Export(source.Method));
                Put(frame, "mThisObj", source.This);
                Put(frame, "mIPOffset", source.Word);
                Put(frame, "mSPOffset", (uint)source.Evaluation.Length);
                Put(frame, "mFields", null);
                Put(frame, "mEvalStack", null);
                Put(frame, "mMethodChecksum", 0u);
                if (!methodsOnly)
                {
                    uint checksum;
                    var types = SlotTypes(source.Method);
                    if (types == null || types.Length != source.Values.Length
                        || !AssemblyRewriter.TryGetSavedMethodChecksum(source.Method, out checksum))
                        return !named && Refuse(id, snapshot, "frame " + i + " " + source.Method.DeclaringType.FullName
                            + "." + source.Method.Name + ": unknown slots or checksum");
                    Put(frame, "mMethodChecksum", checksum);
                    var fields = Array.CreateInstance(fieldType, types.Length);
                    for (int index = 0; index < fields.Length; ++index)
                    {
                        object field = Activator.CreateInstance(fieldType);
                        Put(field, "mIndex", index);
                        Put(field, "mTypeHandle", types[index].TypeHandle);
                        fields.SetValue(field, index);
                    }
                    Put(frame, "mFields", fields);
                    if (source.Evaluation.Length != 0)
                        Put(frame, "mEvalStack", ExportValues(source.Evaluation, referenceType));
                    data[i] = ExportValues(source.Values, referenceType);
                }
                frames.SetValue(frame, i);
            }
            Put(context, "mFrames", frames);
            Put(context, "mSleepTicks", ticks);
            Put(context, "mNativeYieldCall", native);
            if (snapshot.Callback != null)
                Put(context, "mYieldCallback", snapshot.Callback);
            if (snapshot.Yielded.Value != IntPtr.Zero)
                Put(context, "mYieldedMethodHandle", snapshot.Yielded);
            if (data != null)
                inputs.Add(frames, new Input { mFieldData = data });
            return true;
        }

        private static SavedTaskReference Slot(SavedTaskFrame[] frames, IntPtr address)
        {
            if (address == IntPtr.Zero)
                return null;
            var location = new SavedTaskReference(Marshal.ReadInt32(address), Marshal.ReadInt32(address, 4));
            return Valid(frames, location) ? location : null;
        }

        private static bool Valid(SavedTaskFrame[] frames, SavedTaskReference slot)
        {
            return slot != null && (uint)slot.Frame < (uint)frames.Length
                && (uint)slot.Field < (uint)frames[slot.Frame].Values.Length;
        }

        private static Type SlotType(SavedTaskFrame[] frames, SavedTaskReference slot)
        {
            var types = SlotTypes(frames[slot.Frame].Method);
            return types != null && slot.Field < types.Length ? types[slot.Field] : null;
        }

        private static SavedTaskReference Resolve(SavedTaskFrame[] frames, SavedTaskReference slot)
        {
            while (Valid(frames, slot))
            {
                Type type = SlotType(frames, slot);
                if (type == null)
                    return null;
                if (!type.IsByRef)
                    return slot;
                var next = frames[slot.Frame].Values[slot.Field] as SavedTaskReference;
                if (!Valid(frames, next) || next.Frame >= slot.Frame)
                    return null;
                slot = next;
            }
            return null;
        }

        private static IntPtr SlotOperation(Operation op, ulong id, Snapshot state, IntPtr a, IntPtr b)
        {
            var frames = state.Frames;
            var target = Slot(frames, a);
            if (target == null)
                return IntPtr.Zero;
            var type = SlotType(frames, target);
            if (type == null)
                return IntPtr.Zero;
            object value;
            if (op == Operation.GetValue || op == Operation.Resolve)
            {
                var source = Resolve(frames, target);
                if (source == null)
                    return IntPtr.Zero;
                if (op == Operation.Resolve)
                {
                    if (!type.IsByRef || source.Frame >= target.Frame)
                        return IntPtr.Zero;
                    Marshal.WriteInt32(a, source.Frame);
                    Marshal.WriteInt32(a, 4, source.Field);
                    return yes;
                }
                value = frames[source.Frame].Values[source.Field];
                var element = SlotType(frames, source);
                if (element.IsValueType)
                    value = value == null ? Activator.CreateInstance(element) : RuntimeHelpers.GetObjectValue(value);
                return OpaqueReferenceMarshaler.TransferResult(value);
            }
            if (op == Operation.Link)
            {
                var source = Slot(frames, b);
                if (!type.IsByRef || source == null || source.Frame >= target.Frame)
                    return IntPtr.Zero;
                source = Resolve(frames, source);
                if (source == null || SlotType(frames, source) != type.GetElementType())
                    return IntPtr.Zero;
                value = source;
            }
            else if (op == Operation.SetValue)
            {
                value = opaque.MarshalNativeToManaged(b);
                if (type.IsByRef || (value == null ? type.IsValueType || b != IntPtr.Zero : !type.IsInstanceOfType(value)))
                    return IntPtr.Zero;
            }
            else
                return IntPtr.Zero;
            bool changed = state.Active == null
                ? SavedTaskResume.Replace(id, frames, target.Frame, target.Field, value)
                : TaskFrameCapture.Replace(state.Active, state.Owners, frames, target.Frame, target.Field, value);
            return changed ? yes : IntPtr.Zero;
        }
    }
}
