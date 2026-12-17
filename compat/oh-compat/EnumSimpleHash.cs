using System;
using System.Globalization;
using System.Linq;
using System.Reflection;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Resolves an enumeration constant and its name hash.</summary>
    /// <remarks>
    /// The rule is described in <c>docs/scriptcore/Simulator.md</c>. Reflection
    /// over the managed type is only available here, so the rewriter calls this
    /// method in place of the native import.
    /// </remarks>
    public static class EnumSimpleHash
    {
        /// <summary>
        /// Resolve within the underlying width. The original table overwrites
        /// aliases in field order. Its fallback formats the entire input word.
        /// </summary>
        public static string Name(Type type, ulong value)
        {
            return ConstantName(type, value) ?? value.ToString("x", CultureInfo.InvariantCulture);
        }

        public static uint Hash(Type type, ulong value)
        {
            return Fnv1(Name(type, value));
        }

        internal static string ConstantName(Type type, ulong value)
        {
            if (type == null || !type.IsEnum)
                return null;
            ulong mask = Mask(Enum.GetUnderlyingType(type));
            FieldInfo match = null;
            const System.Reflection.FieldAttributes special = System.Reflection.FieldAttributes.SpecialName
                | System.Reflection.FieldAttributes.RTSpecialName;
            foreach (FieldInfo field in type.GetFields(BindingFlags.Public | BindingFlags.NonPublic
                | BindingFlags.Static | BindingFlags.DeclaredOnly))
            {
                if (!field.IsLiteral || field.Name == "value__"
                    || ((field.Attributes & special) != 0 && field.Name == "_Deleted"))
                    continue;
                if ((Bits(field.GetRawConstantValue()) & mask) == (value & mask)
                    && (match == null || field.MetadataToken > match.MetadataToken))
                    match = field;
            }
            return match == null ? null : match.Name;
        }

        private static ulong Mask(Type underlying)
        {
            switch (Type.GetTypeCode(underlying))
            {
                case TypeCode.SByte:
                case TypeCode.Byte:
                    return 0xff;
                case TypeCode.Int16:
                case TypeCode.UInt16:
                case TypeCode.Char:
                    return 0xffff;
                case TypeCode.Int32:
                case TypeCode.UInt32:
                    return 0xffffffff;
                default:
                    return ulong.MaxValue;
            }
        }

        private static ulong Bits(object constant)
        {
            switch (Type.GetTypeCode(constant.GetType()))
            {
                case TypeCode.SByte: return unchecked((ulong)(sbyte)constant);
                case TypeCode.Int16: return unchecked((ulong)(short)constant);
                case TypeCode.Int32: return unchecked((ulong)(int)constant);
                case TypeCode.Int64: return unchecked((ulong)(long)constant);
                case TypeCode.Char: return (char)constant;
                default: return Convert.ToUInt64(constant, CultureInfo.InvariantCulture);
            }
        }

        /// <summary>32-bit FNV-1 over the UTF-8 bytes, lowercasing ASCII letters.</summary>
        public static uint Fnv1(string text)
        {
            uint hash = 0x811c9dc5;
            foreach (byte value in Encoding.UTF8.GetBytes(text))
            {
                int unit = value >= (byte)'A' && value <= (byte)'Z' ? value + 32 : (sbyte)value;
                hash = unchecked(hash * 0x01000193) ^ unchecked((uint)unit);
            }
            return hash;
        }

        /// <summary>Redirect both wrappers while the original enum type is available.</summary>
        public static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var simulator = module.GetType("ScriptCore.Simulator");
            if (simulator == null)
                return false;
            bool name = RedirectWrapper(simulator, "Name", "System.String");
            bool hash = RedirectWrapper(simulator, "Hash", "System.UInt32");
            return name || hash;
        }

        private static bool RedirectWrapper(TypeDefinition simulator, string operation, string result)
        {
            string name = "GetEnumSimple" + operation;
            var parameters = new[] { "System.Type", "System.UInt64" };
            var wrapper = simulator.Methods.SingleOrDefault(method =>
                method.Name == name && !method.IsStatic && method.HasBody
                && method.ReturnType.FullName == result
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(parameters));
            if (wrapper == null)
                return false;
            var body = wrapper.Body.Instructions;
            if (body.Count != 4 || body[0].OpCode != OpCodes.Ldarg_1 || body[1].OpCode != OpCodes.Ldarg_2
                || body[2].OpCode != OpCodes.Call || body[3].OpCode != OpCodes.Ret)
                return false;
            var native = body[2].Operand as MethodDefinition;
            if (native == null || native.DeclaringType != simulator || !native.IsStatic || !native.IsPInvokeImpl
                || native.PInvokeInfo.EntryPoint != "MonoScriptHost_" + name
                || native.ReturnType.FullName != result
                || !native.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(parameters))
                return false;
            body[2].Operand = simulator.Module.ImportReference(typeof(EnumSimpleHash).GetMethod(operation));
            return true;
        }
    }
}
