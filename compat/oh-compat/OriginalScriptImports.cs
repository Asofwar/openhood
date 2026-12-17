using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Typed callers of the original exports whose managed metadata
    /// provides no self-contained Windows representation. The same managed
    /// references and counted pins are used by the generated Mono aliases.</summary>
    public static class OriginalScriptImports
    {
        private const string Library = "OpenHoodTaskBridge";

        [DllImport(Library, EntryPoint = "Simulator_AppendToScriptErrorFileImpl", ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.I1)]
        public static extern bool AppendToScriptErrorFile(uint fileHandle,
            [In, MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(StreamBufferMarshaler),
                MarshalCookie = "chars")] char[] text);

        [DllImport(Library, EntryPoint = "Serializer_GetAssemblyHashCode", ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
        public static extern object GetAssemblyHashCode(
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            Assembly assembly);

        // The descriptor table is an array of ScriptCore.PersistFastField. The
        // assembly defines that value type after this bridge has been loaded.
        // An opaque reference preserves Length and writes to the very same array.
        [DllImport(Library, EntryPoint = "Serializer_LookupFieldOffsets", ExactSpelling = true)]
        public static extern uint LookupFieldOffsets(
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            Array fastFields);

        [DllImport(Library, EntryPoint = "Serializer_ReadFastFields", ExactSpelling = true)]
        public static extern int ReadFastFields(
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            object value,
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            Array fastFields, uint stream);

        [DllImport(Library, EntryPoint = "Serializer_WriteFastFields", ExactSpelling = true)]
        public static extern uint WriteFastFields(
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            object value,
            [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            Array fastFields, uint stream);

        [DllImport(Library, EntryPoint = "TaskControl_GetTaskContext", ExactSpelling = true)]
        private static extern bool GetContext(ulong id, bool methodsOnly,
            [In, MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            object box);

        [DllImport(Library, EntryPoint = "TaskControl_SetTaskContext", ExactSpelling = true)]
        private static extern bool SetContext(ulong id,
            [In, MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
            object box);

        // A context contains nested arrays, object references and a delegate.
        // Boxing the value keeps those references under the GC's write barrier.
        public static bool GetTaskContext<T>(ulong id, bool methodsOnly, out T context) where T : struct
        {
            context = default(T);
            if (typeof(T).FullName != "ScriptCore.TaskContext")
                return false;
            object box = context;
            if (!GetContext(id, methodsOnly, box))
                return false;
            context = (T)box;
            return true;
        }

        public static bool SetTaskContext<T>(ulong id, ref T context) where T : struct
        {
            return typeof(T).FullName == "ScriptCore.TaskContext" && SetContext(id, context);
        }

        [DllImport(Library, EntryPoint = "TaskControl_GetMethodChecksum", ExactSpelling = true)]
        private static extern bool Checksum(IntPtr handle, out uint checksum);

        // A constructed generic method cannot in general be recovered by
        // enumerating its declaring type. Keep the typed method for this call.
        [ThreadStatic] private static MethodBase currentMethod;

        public static bool GetMethodChecksum(MethodBase method, out uint checksum)
        {
            checksum = 0;
            if (method == null)
                return false;
            var previous = currentMethod;
            currentMethod = method;
            try { return Checksum(method.MethodHandle.Value, out checksum); }
            finally { currentMethod = previous; }
        }

        internal static MethodBase ResolveMethod(IntPtr value)
        {
            if (value == IntPtr.Zero)
                return null;
            var method = currentMethod;
            if (method != null && method.MethodHandle.Value == value)
                return method;

            // A direct native caller may supply RuntimeMethodHandle.Value.
            // Compare live reflection handles only. Never reconstruct a Mono
            // method or invoke native code from an untrusted integer.
            const BindingFlags scope = BindingFlags.Public | BindingFlags.NonPublic
                | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type[] types;
                try { types = assembly.GetTypes(); }
                catch (ReflectionTypeLoadException error) { types = error.Types; }
                catch (NotSupportedException) { continue; }
                foreach (var type in types)
                {
                    if (type == null)
                        continue;
                    try
                    {
                        foreach (var candidate in type.GetMethods(scope))
                            if (candidate.MethodHandle.Value == value)
                                return candidate;
                        foreach (var candidate in type.GetConstructors(scope))
                            if (candidate.MethodHandle.Value == value)
                                return candidate;
                    }
                    catch (TypeLoadException) { }
                    catch (NotSupportedException) { }
                }
            }
            return null;
        }
    }
}
