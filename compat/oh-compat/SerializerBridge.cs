using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>The script owns the field tables and objects. Native stream
    /// operations borrow only pinned primitive arrays and packed bytes.</summary>
    public static class SerializerBridge
    {
        private const BindingFlags Member = BindingFlags.Instance | BindingFlags.NonPublic
            | BindingFlags.Public | BindingFlags.DeclaredOnly;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate uint Visitor(uint op, IntPtr value, IntPtr table, uint stream, uint width);
        private static readonly Visitor visitor = Visit;
        private static readonly Dictionary<IntPtr, FieldInfo> fields = new Dictionary<IntPtr, FieldInfo>();
        private static readonly ConditionalWeakTable<Array, Layout> layouts = new ConditionalWeakTable<Array, Layout>();
        private static readonly Dictionary<Type, List<KeyValuePair<long[], Layout>>> compiled
            = new Dictionary<Type, List<KeyValuePair<long[], Layout>>>();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_serializer_enable_v1", ExactSpelling = true)]
        private static extern int Register(IntPtr callback);
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_serializer_width", ExactSpelling = true)]
        private static extern uint Width(uint code);
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_serializer_bytes_v1", ExactSpelling = true)]
        private static extern uint Transfer(uint stream, IntPtr data, int length, int write);
        [DllImport("mono-2.0-sgen.dll", EntryPoint = "mono_field_get_offset",
            CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        private static extern int FieldOffset(IntPtr field);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr HashCallback(IntPtr token);
        private static readonly HashCallback hashCallback = AssemblyHash;
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_serializer_enable_hash_v1", ExactSpelling = true)]
        private static extern int RegisterHash(IntPtr callback);
        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_serializer_hash_image_v1", ExactSpelling = true)]
        private static extern ulong HashImage(IntPtr bytes, int length);

        private static IntPtr AssemblyHash(IntPtr token)
        {
            try
            {
                var assembly = OpaqueReferenceMarshaler.GetInstance(string.Empty).MarshalNativeToManaged(token) as Assembly;
                if (assembly == null || assembly.IsDynamic) return IntPtr.Zero;
                byte[] bytes = SavedTaskLayout.OriginalImage(assembly.GetName().Name);
                if (bytes == null && !string.IsNullOrEmpty(assembly.Location))
                    bytes = System.IO.File.ReadAllBytes(assembly.Location);
                if (bytes == null || bytes.Length == 0) return IntPtr.Zero;
                var pin = GCHandle.Alloc(bytes, GCHandleType.Pinned);
                try
                {
                    ulong hash = HashImage(pin.AddrOfPinnedObject(), bytes.Length);
                    return OpaqueReferenceMarshaler.TransferResult(hash);
                }
                finally { pin.Free(); }
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Could not hash the assembly image. " + error.Message);
                return IntPtr.Zero;
            }
        }

        internal static void Enable()
        {
            if (Register(Marshal.GetFunctionPointerForDelegate(visitor)) != 1
                || RegisterHash(Marshal.GetFunctionPointerForDelegate(hashCallback)) != 1)
                throw new InvalidOperationException("Could not register the serializer.");
        }

        // Capture the runtime handle directly from the managed field access.
        // Never forward a value reconstructed from a save to the Mono API.
        public static RuntimeFieldHandle Capture(FieldInfo field)
        {
            RuntimeFieldHandle handle = field.FieldHandle;
            if (!field.IsStatic)
                lock (fields) fields[handle.Value] = field;
            return handle;
        }

        private static uint Code(Type type)
        {
            if (type.IsEnum) type = Enum.GetUnderlyingType(type);
            if (type == typeof(bool)) return 2;
            if (type == typeof(byte)) return 3;
            if (type == typeof(double)) return 7;
            if (type == typeof(short)) return 8;
            if (type == typeof(int)) return 9;
            if (type == typeof(long)) return 10;
            if (type == typeof(sbyte)) return 11;
            if (type == typeof(float)) return 12;
            if (type == typeof(ushort)) return 13;
            if (type == typeof(uint)) return 14;
            if (type == typeof(ulong)) return 15;
            return 0;
        }

        private sealed class Table
        {
            internal readonly FieldInfo CodeField, OffsetField;
            internal Table(Array table)
            {
                var type = table.GetType().GetElementType();
                if (table.Rank != 1 || table.GetLowerBound(0) != 0 || !type.IsValueType
                    || type.FullName != "ScriptCore.PersistFastField" || type.Assembly.GetName().Name != "ScriptCore")
                    throw new ArgumentException("Invalid fast field table.");
                CodeField = type.GetField("mPersistedTypeCode", Member);
                OffsetField = type.GetField("mRuntimeFieldHandleOrOffset", Member);
                if (CodeField == null || CodeField.FieldType != typeof(uint)
                    || OffsetField == null || OffsetField.FieldType != typeof(IntPtr))
                    throw new InvalidOperationException("Unexpected fast field layout.");
            }
        }

        private static uint Lookup(Array table)
        {
            var schema = new Table(table);
            uint size = 0;
            for (int i = 0; i < table.Length; i++)
            {
                object item = table.GetValue(i);
                uint code = (uint)schema.CodeField.GetValue(item);
                uint width = Width(code);
                var token = (IntPtr)schema.OffsetField.GetValue(item);
                FieldInfo field;
                lock (fields) fields.TryGetValue(token, out field);
                int offset = -1;
                if (width != 0 && field != null && Code(field.FieldType) == code)
                    offset = FieldOffset(field.FieldHandle.Value);
                if (offset < 0)
                    schema.CodeField.SetValue(item, 0u);
                else
                    size = checked(size + width);
                schema.OffsetField.SetValue(item, new IntPtr(offset));
                table.SetValue(item, i);
            }
            layouts.Remove(table);
            return size;
        }

        private static FieldInfo Resolve(Type type, int offset, uint code)
        {
            for (; type != null; type = type.BaseType)
                foreach (var field in type.GetFields(Member))
                    if (Code(field.FieldType) == code && FieldOffset(field.FieldHandle.Value) == offset)
                        return field;
            throw new MissingFieldException("The fast field table does not match the object.");
        }

        // The script can copy the fast prefix into a shorter array after
        // lookup. Compile against the actual table it passes on first use.
        private sealed class Layout
        {
            internal readonly int Size;
            internal readonly Action<object, byte[]> Load, Save;

            internal Layout(Array table, Type type)
            {
                var schema = new Table(table);
                var load = Method("load");
                var save = Method("save");
                var read = load.GetILGenerator();
                var write = save.GetILGenerator();
                int size = 0;
                for (int i = 0; i < table.Length; i++)
                {
                    object item = table.GetValue(i);
                    uint code = (uint)schema.CodeField.GetValue(item);
                    int offset = ((IntPtr)schema.OffsetField.GetValue(item)).ToInt32();
                    int length = (int)Width(code);
                    if (offset < 0 || length == 0) continue;
                    if (type != null)
                    {
                        var field = Resolve(type, offset, code);
                        Address(read, field);
                        BufferAddress(read, size);
                        Copy(read, length);
                        BufferAddress(write, size);
                        Address(write, field);
                        Copy(write, length);
                    }
                    size = checked(size + length);
                }
                Size = size;
                if (type != null)
                {
                    Load = Finish(load, read);
                    Save = Finish(save, write);
                }
            }

            /// <summary>Every save and every load makes field tables of its own for the same
            /// classes. The compiled copies depend on the class and the listed fields only.</summary>
            internal static Layout For(Array table, Type type)
            {
                var schema = new Table(table);
                var listed = new long[table.Length];
                for (int i = 0; i < listed.Length; i++)
                {
                    object item = table.GetValue(i);
                    long offset = ((IntPtr)schema.OffsetField.GetValue(item)).ToInt32();
                    listed[i] = offset << 32 | (uint)schema.CodeField.GetValue(item);
                }
                lock (compiled)
                {
                    List<KeyValuePair<long[], Layout>> known;
                    if (!compiled.TryGetValue(type, out known))
                        compiled.Add(type, known = new List<KeyValuePair<long[], Layout>>());
                    foreach (var entry in known)
                        if (entry.Key.SequenceEqual(listed)) return entry.Value;
                    var layout = new Layout(table, type);
                    known.Add(new KeyValuePair<long[], Layout>(listed, layout));
                    return layout;
                }
            }

            private static DynamicMethod Method(string op)
            {
                return new DynamicMethod("persist_" + op, typeof(void), new[] { typeof(object), typeof(byte[]) },
                    typeof(SerializerBridge).Module, true);
            }

            private static void Address(ILGenerator il, FieldInfo field)
            {
                il.Emit(OpCodes.Ldarg_0);
                il.Emit(field.DeclaringType.IsValueType ? OpCodes.Unbox : OpCodes.Castclass, field.DeclaringType);
                il.Emit(OpCodes.Ldflda, field);
            }

            private static void BufferAddress(ILGenerator il, int start)
            {
                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Ldc_I4, start);
                il.Emit(OpCodes.Ldelema, typeof(byte));
            }

            private static void Copy(ILGenerator il, int length)
            {
                il.Emit(OpCodes.Ldc_I4, length);
                il.Emit(OpCodes.Unaligned, (byte)1);
                il.Emit(OpCodes.Cpblk);
            }

            private static Action<object, byte[]> Finish(DynamicMethod method, ILGenerator il)
            {
                il.Emit(OpCodes.Ret);
                return (Action<object, byte[]>)method.CreateDelegate(typeof(Action<object, byte[]>));
            }
        }

        private static uint Block(Array data, uint stream, bool write)
        {
            int length = Buffer.ByteLength(data);
            if (length == 0) return Transfer(stream, IntPtr.Zero, 0, write ? 1 : 0);
            var pin = GCHandle.Alloc(data, GCHandleType.Pinned);
            try { return Transfer(stream, pin.AddrOfPinnedObject(), length, write ? 1 : 0); }
            finally { pin.Free(); }
        }

        private static uint Visit(uint op, IntPtr value, IntPtr meta, uint stream, uint width)
        {
            try
            {
                var handles = OpaqueReferenceMarshaler.GetInstance(string.Empty);
                var table = handles.MarshalNativeToManaged(meta) as Array;
                if (op == 0) return Lookup(table);
                object obj = handles.MarshalNativeToManaged(value);
                // A null read target skips the fields. A stale non-null root
                // must fail before advancing the stream.
                if (value != IntPtr.Zero && obj == null) return 0;
                if (op == 3 || op == 4)
                {
                    var array = obj as Array;
                    if (array == null || width == 0 || Width(Code(array.GetType().GetElementType())) != width
                        || (long)width * array.LongLength != Buffer.ByteLength(array)) return 0;
                    return Block(array, stream, op == 4);
                }
                if (op != 1 && op != 2 || obj == null && op == 2) return 0;
                Layout layout;
                if (obj == null)
                    layout = new Layout(table, null);
                else
                    layout = layouts.GetValue(table, key => Layout.For(key, obj.GetType()));
                var bytes = new byte[layout.Size];
                if (op == 2) layout.Save(obj, bytes);
                uint success = Block(bytes, stream, op == 2);
                if (op == 1 && obj != null && success != 0) layout.Load(obj, bytes);
                return success;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Persisted field transfer failed. " + error.Message);
                return 0;
            }
        }
    }
}
