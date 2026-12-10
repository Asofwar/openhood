using System;
using System.Globalization;
using System.Linq;
using System.Reflection;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Hashes an enumeration value by the name of its constant.</summary>
    /// <remarks>
    /// The rule is described in <c>docs/scriptcore/Simulator.md</c>. Reflection
    /// over the managed type is only available here, so the rewriter calls this
    /// method in place of the native import.
    /// </remarks>
    public static class EnumSimpleHash
    {
        private const string Entry = "MonoScriptHost_GetEnumSimpleHash";

        /// <summary>
        /// Hashes the name of the first constant equal to the value within the
        /// underlying width, or the value's lowercase hexadecimal text.
        /// </summary>
        public static uint Hash(Type type, ulong value)
        {
            string name = ConstantName(type, value);
            return Fnv1(name ?? value.ToString("x", CultureInfo.InvariantCulture));
        }

        private static string ConstantName(Type type, ulong value)
        {
            if (type == null || !type.IsEnum)
                return null;
            ulong mask = Mask(Enum.GetUnderlyingType(type));
            foreach (FieldInfo field in type.GetFields(BindingFlags.Public | BindingFlags.Static))
            {
                if (field.IsLiteral && (Bits(field.GetRawConstantValue()) & mask) == (value & mask))
                    return field.Name;
            }
            return null;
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

        /// <summary>Points the managed wrapper of the native import at <see cref="Hash"/>.</summary>
        public static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var simulator = module.GetType("ScriptCore.Simulator");
            var wrapper = simulator == null ? null : simulator.Methods.SingleOrDefault(method =>
                method.Name == "GetEnumSimpleHash" && method.HasBody && method.Parameters.Count == 2);
            if (wrapper == null)
                return false;
            var body = wrapper.Body.Instructions;
            if (body.Count != 4 || body[2].OpCode != OpCodes.Call || body[3].OpCode != OpCodes.Ret)
                return false;
            var native = body[2].Operand as MethodDefinition;
            if (native == null || native.DeclaringType != simulator || !native.IsStatic || !native.IsPInvokeImpl
                || native.PInvokeInfo.EntryPoint != Entry
                || native.ReturnType.FullName != "System.UInt32"
                || !native.Parameters.Select(parameter => parameter.ParameterType.FullName)
                    .SequenceEqual(new[] { "System.Type", "System.UInt64" }))
                return false;
            body[2].Operand = module.ImportReference(typeof(EnumSimpleHash).GetMethod("Hash"));
            return true;
        }
    }
}
