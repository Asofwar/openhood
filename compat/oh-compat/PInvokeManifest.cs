using System;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>Inspects the native boundary of already loaded managed assemblies.</summary>
    public static class PInvokeManifest
    {
        /// <summary>
        /// Describes the monitored imports as UTF-8 JSON without calling the imported methods.
        /// Each unsupported declaration retains its identity and includes an error.
        /// </summary>
        public static byte[] Describe(byte[] simpleAssemblyNameUtf8)
        {
            if (IntPtr.Size != 8 || Environment.OSVersion.Platform != PlatformID.Win32NT)
                throw new PlatformNotSupportedException("The import manifest targets Windows x64.");

            var assemblyName = new UTF8Encoding(false, true).GetString(simpleAssemblyNameUtf8);
            var imports = new List<MethodInfo>();
            foreach (var type in FindLoadedAssembly(assemblyName).GetTypes())
            {
                foreach (var method in type.GetMethods(BindingFlags.Public | BindingFlags.NonPublic
                    | BindingFlags.Static | BindingFlags.Instance | BindingFlags.DeclaredOnly))
                {
                    if ((method.Attributes & MethodAttributes.PinvokeImpl) != 0)
                        imports.Add(method);
                }
            }
            imports.Sort((left, right) => left.MetadataToken.CompareTo(right.MetadataToken));

            var output = new StringBuilder().Append('[');
            var wroteImport = false;
            foreach (var method in imports)
            {
                var import = (DllImportAttribute)Attribute.GetCustomAttribute(
                    method, typeof(DllImportAttribute), false);
                if (import == null)
                    throw new InvalidOperationException("Import has no DllImport metadata: " + method.Name);
                if (!IsMonitoredModule(import.Value))
                    continue;
                if (wroteImport)
                    output.Append(',');
                WriteImport(output, assemblyName, method, import);
                wroteImport = true;
            }
            output.Append(']');
            return Encoding.UTF8.GetBytes(output.ToString());
        }

        private static Assembly FindLoadedAssembly(string name)
        {
            Assembly match = null;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (!String.Equals(assembly.GetName().Name, name, StringComparison.Ordinal))
                    continue;
                if (match != null)
                    throw new InvalidOperationException("Multiple loaded assemblies named " + name + ".");
                match = assembly;
            }
            if (match == null)
                throw new InvalidOperationException("Assembly is not loaded: " + name);
            return match;
        }

        private static bool IsMonitoredModule(string module)
        {
            if (module.EndsWith(".dll", StringComparison.OrdinalIgnoreCase))
                module = module.Substring(0, module.Length - 4);
            return String.Equals(module, "Sims3Common", StringComparison.OrdinalIgnoreCase)
                || String.Equals(module, "UTFConnector", StringComparison.OrdinalIgnoreCase);
        }

        private static void WriteImport(StringBuilder output, string assembly, MethodInfo method,
            DllImportAttribute import)
        {
            string failure = null;
            if (!method.IsStatic || method.ContainsGenericParameters
                || (method.CallingConvention & CallingConventions.VarArgs) != 0)
                failure = "Only non-generic, static, fixed-arity imports are supported.";
            else if (import.CallingConvention != CallingConvention.Winapi
                && import.CallingConvention != CallingConvention.Cdecl
                && import.CallingConvention != CallingConvention.StdCall)
                failure = "Unsupported calling convention " + import.CallingConvention + ".";
            else if ((method.GetMethodImplementationFlags() & MethodImplAttributes.PreserveSig) == 0)
                failure = "HRESULT translation changes the native return signature.";

            var resultMarshal = ReadMarshalAs(method.ReturnParameter);
            var result = Lower(method.ReturnType, resultMarshal, import.CharSet, true, "return", ref failure);
            output.Append("{\"assembly\":");
            WriteString(output, assembly);
            output.Append(",\"token\":").Append(method.MetadataToken.ToString(CultureInfo.InvariantCulture));
            output.Append(",\"class\":");
            WriteString(output, method.DeclaringType.FullName);
            output.Append(",\"module\":");
            WriteString(output, import.Value);
            output.Append(",\"entry_point\":");
            WriteString(output, String.IsNullOrEmpty(import.EntryPoint) ? method.Name : import.EntryPoint);
            output.Append(",\"result\":");
            WriteString(output, result);
            output.Append(",\"arguments\":[");
            var arguments = method.GetParameters();
            for (var index = 0; index < arguments.Length; index++)
            {
                if (index != 0)
                    output.Append(',');
                var argument = arguments[index];
                var name = argument.Name ?? ("#" + (index + 1).ToString(CultureInfo.InvariantCulture));
                var marshal = ReadMarshalAs(argument);
                var kind = Lower(argument.ParameterType, marshal, import.CharSet, false,
                    name, ref failure);
                output.Append("{\"name\":");
                WriteString(output, name);
                output.Append(",\"kind\":");
                WriteString(output, kind);
                output.Append(",\"marshal\":");
                WriteMarshal(output, marshal);
                output.Append(",\"opaque_reference\":")
                    .Append(NeedsOpaqueReference(argument.ParameterType, marshal) ? "true" : "false");
                output.Append(",\"flags\":").Append(((int)argument.Attributes).ToString(CultureInfo.InvariantCulture))
                    .Append('}');
            }
            output.Append("],\"error\":");
            WriteString(output, failure);
            output.Append(",\"calling_convention\":");
            WriteString(output, import.CallingConvention.ToString());
            output.Append(",\"char_set\":");
            WriteString(output, import.CharSet.ToString());
            output.Append(",\"result_marshal\":");
            WriteMarshal(output, resultMarshal);
            if (resultMarshal != null && resultMarshal.Value == UnmanagedType.CustomMarshaler)
            {
                // Mono lowers both strings and arrays with a custom marshaler
                // to ptr. Preserve the actual types for the original export.
                output.Append(",\"result_type\":");
                WriteString(output, method.ReturnType.FullName);
                output.Append(",\"result_marshaler\":");
                var custom = resultMarshal.MarshalTypeRef;
                WriteString(output, custom == null ? resultMarshal.MarshalType : custom.FullName);
            }
            output.Append(",\"opaque_reference_result\":")
                .Append(NeedsOpaqueReference(method.ReturnType, resultMarshal) ? "true" : "false");
            output.Append('}');
        }

        private static MarshalAsAttribute ReadMarshalAs(ParameterInfo value)
        {
            return (MarshalAsAttribute)Attribute.GetCustomAttribute(value, typeof(MarshalAsAttribute), false);
        }

        private static string Lower(Type type, MarshalAsAttribute marshal, CharSet charSet,
            bool isReturn, string name, ref string failure)
        {
            try
            {
                return LowerType(type, marshal, charSet, isReturn);
            }
            catch (ArgumentException error)
            {
                if (failure == null)
                    failure = name + ": " + error.Message;
                return null;
            }
            catch (NotSupportedException error)
            {
                if (failure == null)
                    failure = name + ": " + error.Message;
                return null;
            }
        }

        private static string LowerType(Type type, MarshalAsAttribute marshal, CharSet charSet,
            bool isReturn)
        {
            // UI.ChangeLocale declares a return marshaler even though its
            // managed signature has no return value.
            if (type == typeof(void) && isReturn)
                return "void";
            if (type.IsByRef)
                return "ptr";
            if (marshal != null && marshal.Value == UnmanagedType.CustomMarshaler)
                return "ptr";
            if (type.IsEnum)
                type = Enum.GetUnderlyingType(type);
            if (type == typeof(bool))
                return LowerBoolean(marshal);
            // Classic Mono emits the scalar as declared. Its scalar and char
            // emitters leave the argument type intact even with MarshalAs.
            if (type == typeof(char)) return "u16";
            if (type == typeof(sbyte)) return "i8";
            if (type == typeof(byte)) return "u8";
            if (type == typeof(short)) return "i16";
            if (type == typeof(ushort)) return "u16";
            if (type == typeof(int)) return "i32";
            if (type == typeof(uint)) return "u32";
            if (type == typeof(long)) return "i64";
            if (type == typeof(ulong)) return "u64";
            if (type == typeof(float)) return "f32";
            if (type == typeof(double)) return "f64";
            if (marshal != null)
                return LowerExplicit(type, marshal.Value, charSet);
            if (type == typeof(string))
                return IsWide(charSet) ? "wstr" : "cstr";
            if (type == typeof(IntPtr) || type == typeof(UIntPtr) || type == typeof(HandleRef)
                || typeof(SafeHandle).IsAssignableFrom(type) || type.IsPointer
                || type.IsArray || typeof(Delegate).IsAssignableFrom(type)
                || type == typeof(StringBuilder))
                return "ptr";
            if (NeedsOpaqueReference(type, null)
                || (type.IsClass && (type.IsLayoutSequential || type.IsExplicitLayout)))
                return "ptr";
            if (type == typeof(DateTime) && !isReturn)
                return "f64"; // Mono converts DateTime arguments to OLE DATE.
            if (type.IsValueType && !type.IsGenericType && (type.IsLayoutSequential || type.IsExplicitLayout))
            {
                // Mono computes the unmanaged layout including packing and field MarshalAs.
                var size = Marshal.SizeOf(type);
                if (size > 0)
                    return "aggregate:" + size.ToString(CultureInfo.InvariantCulture);
            }
            throw new NotSupportedException("No native ABI for " + type + ".");
        }

        private static bool NeedsOpaqueReference(Type type, MarshalAsAttribute marshal)
        {
            if (marshal != null)
                return false;
            if (type.IsByRef)
                type = type.GetElementType();
            // The stub-only rewrite installs an explicit custom marshaler for
            // references that carry neither a native layout nor an encoding.
            return (type.IsClass || type.IsInterface)
                && !type.IsLayoutSequential && !type.IsExplicitLayout
                && !type.IsArray && !typeof(Delegate).IsAssignableFrom(type)
                && type != typeof(string) && type != typeof(StringBuilder)
                && !typeof(SafeHandle).IsAssignableFrom(type);
        }

        private static string LowerBoolean(MarshalAsAttribute marshal)
        {
            if (marshal == null || marshal.Value == UnmanagedType.Bool)
                return "i32";
            switch (marshal.Value)
            {
                case UnmanagedType.I1: return "i8";
                case UnmanagedType.U1: return "u8";
                case UnmanagedType.VariantBool: return "i16";
                default:
                    throw new NotSupportedException("Unsupported Boolean MarshalAs " + marshal.Value + ".");
            }
        }

        private static string LowerExplicit(Type type, UnmanagedType marshal, CharSet charSet)
        {
            switch (marshal)
            {
                case UnmanagedType.LPStr:
                case (UnmanagedType)0x30: // LPUTF8Str in later runtime profiles.
                    if (type == typeof(string)) return "cstr";
                    break;
                case UnmanagedType.LPWStr:
                    if (type == typeof(string)) return "wstr";
                    break;
                case UnmanagedType.LPTStr:
                    if (type == typeof(string)) return "wstr";
                    break;
                case UnmanagedType.BStr:
                    if (type == typeof(string)) return "bstr";
                    break;
                case UnmanagedType.LPArray:
                case UnmanagedType.SafeArray:
                case UnmanagedType.IUnknown:
                case UnmanagedType.IDispatch:
                case UnmanagedType.Interface:
                case UnmanagedType.FunctionPtr:
                case UnmanagedType.SysInt:
                case UnmanagedType.SysUInt:
                case UnmanagedType.LPStruct: return "ptr";
            }
            if (type == typeof(StringBuilder) && (marshal == UnmanagedType.LPStr
                || marshal == UnmanagedType.LPWStr || marshal == UnmanagedType.LPTStr
                || (int)marshal == 0x30))
                return "ptr";
            throw new NotSupportedException("MarshalAs " + marshal + " is unsupported for " + type
                + " (" + charSet + ").");
        }

        private static bool IsWide(CharSet charSet)
        {
            return charSet == CharSet.Unicode || charSet == CharSet.Auto;
        }

        private static void WriteMarshal(StringBuilder output, MarshalAsAttribute marshal)
        {
            WriteString(output, marshal == null ? null : marshal.Value.ToString());
        }

        private static void WriteString(StringBuilder output, string value)
        {
            if (value == null)
            {
                output.Append("null");
                return;
            }
            output.Append('"');
            foreach (var character in value)
            {
                if (character == '"' || character == '\\')
                    output.Append('\\').Append(character);
                else if (character < ' ')
                    output.Append("\\u").Append(((int)character).ToString("x4", CultureInfo.InvariantCulture));
                else
                    output.Append(character);
            }
            output.Append('"');
        }
    }
}
