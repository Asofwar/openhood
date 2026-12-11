using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>
    /// Exact comparison and a lossless text form for values that cross replaced methods.
    /// Floating-point values compare and encode by their bits, so <c>-0.0</c> differs from
    /// <c>0.0</c> and NaN payloads are kept.
    /// </summary>
    public static class ReplacementValues
    {
        /// <summary>Compares two results exactly.</summary>
        public static bool Same(object left, object right)
        {
            if (left == null || right == null)
                return left == null && right == null;
            if (left is float && right is float)
                return Bits((float)left) == Bits((float)right);
            if (left is double && right is double)
                return BitConverter.DoubleToInt64Bits((double)left) == BitConverter.DoubleToInt64Bits((double)right);
            var leftArray = left as Array;
            var rightArray = right as Array;
            if (leftArray != null || rightArray != null)
            {
                if (leftArray == null || rightArray == null || leftArray.GetType() != rightArray.GetType()
                    || leftArray.Rank != 1 || leftArray.Length != rightArray.Length)
                    return false;
                for (int index = 0; index < leftArray.Length; index++)
                    if (!Same(leftArray.GetValue(index), rightArray.GetValue(index)))
                        return false;
                return true;
            }
            return left.GetType() == right.GetType() && left.Equals(right);
        }

        /// <summary>Encodes a value as text without tabs or line breaks.</summary>
        public static string Encode(object value)
        {
            if (value == null)
                return "~";
            var type = value.GetType();
            if (type.IsEnum)
                return "e:" + Convert.ToInt64(value, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture);
            switch (Type.GetTypeCode(type))
            {
                case TypeCode.Boolean: return (bool)value ? "b:1" : "b:0";
                case TypeCode.Char: return "c:" + ((int)(char)value).ToString(CultureInfo.InvariantCulture);
                case TypeCode.SByte:
                case TypeCode.Int16:
                case TypeCode.Int32:
                case TypeCode.Int64:
                    return "i:" + Convert.ToInt64(value, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture);
                case TypeCode.Byte:
                case TypeCode.UInt16:
                case TypeCode.UInt32:
                case TypeCode.UInt64:
                    return "u:" + Convert.ToUInt64(value, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture);
                case TypeCode.Single: return "f:" + Bits((float)value).ToString("x8", CultureInfo.InvariantCulture);
                case TypeCode.Double:
                    return "d:" + BitConverter.DoubleToInt64Bits((double)value).ToString("x16", CultureInfo.InvariantCulture);
                case TypeCode.String: return "s:" + Escape((string)value);
            }
            var array = value as Array;
            if (array != null && array.Rank == 1)
            {
                var text = new StringBuilder("a:").Append(array.Length.ToString(CultureInfo.InvariantCulture));
                foreach (var item in array)
                    text.Append('|').Append(Encode(item).Replace("%", "%25").Replace("|", "%7C"));
                return text.ToString();
            }
            return "?:" + Escape(type.FullName);
        }

        /// <summary>Decodes a value produced by <see cref="Encode"/> as the given type.</summary>
        public static object Decode(string text, Type type)
        {
            if (text == "~")
                return null;
            if (text.Length < 2 || text[1] != ':' || text[0] == '?')
                throw new FormatException("Value cannot be replayed.");
            string payload = text.Substring(2);
            if (type.IsEnum)
                return Enum.ToObject(type, long.Parse(payload, CultureInfo.InvariantCulture));
            switch (text[0])
            {
                case 'b': return payload == "1";
                case 'c': return (char)int.Parse(payload, CultureInfo.InvariantCulture);
                case 'i': return Convert.ChangeType(long.Parse(payload, CultureInfo.InvariantCulture), type, CultureInfo.InvariantCulture);
                case 'u': return Convert.ChangeType(ulong.Parse(payload, CultureInfo.InvariantCulture), type, CultureInfo.InvariantCulture);
                case 'f': return BitConverter.ToSingle(BitConverter.GetBytes(int.Parse(payload, NumberStyles.HexNumber, CultureInfo.InvariantCulture)), 0);
                case 'd': return BitConverter.Int64BitsToDouble(long.Parse(payload, NumberStyles.HexNumber, CultureInfo.InvariantCulture));
                case 's': return Unescape(payload);
                case 'a':
                    var items = payload.Split('|');
                    var element = type.GetElementType();
                    var array = Array.CreateInstance(element, int.Parse(items[0], CultureInfo.InvariantCulture));
                    for (int index = 0; index < array.Length; index++)
                        array.SetValue(Decode(items[index + 1].Replace("%7C", "|").Replace("%25", "%"), element), index);
                    return array;
            }
            throw new FormatException("Unknown value kind " + text[0] + ".");
        }

        private static int Bits(float value)
        {
            return BitConverter.ToInt32(BitConverter.GetBytes(value), 0);
        }

        private static string Escape(string value)
        {
            var text = new StringBuilder(value.Length);
            foreach (char c in value)
            {
                if (c == '\\')
                    text.Append("\\\\");
                else if (c < ' ' || c == '\u007f' || char.IsSurrogate(c) || c == (char)0x2028 || c == (char)0x2029 || c == '|' || c == '%')
                    text.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                else
                    text.Append(c);
            }
            return text.ToString();
        }

        private static string Unescape(string value)
        {
            var text = new StringBuilder(value.Length);
            for (int index = 0; index < value.Length; index++)
            {
                char c = value[index];
                if (c != '\\')
                {
                    text.Append(c);
                    continue;
                }
                if (index + 1 < value.Length && value[index + 1] == '\\')
                {
                    text.Append('\\');
                    index++;
                    continue;
                }
                if (index + 5 >= value.Length || value[index + 1] != 'u')
                    throw new FormatException("Truncated escape.");
                text.Append((char)int.Parse(value.Substring(index + 2, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture));
                index += 5;
            }
            return text.ToString();
        }
    }

    /// <summary>One recorded call of a replaced method.</summary>
    public sealed class RecordedCall
    {
        public readonly ReplacementTarget Target;
        public readonly MethodInfo Original;
        public readonly object[] Arguments;
        public readonly object Expected;
        public readonly long Line;

        internal RecordedCall(ReplacementTarget target, MethodInfo original, object[] arguments, object expected, long line)
        {
            Target = target;
            Original = original;
            Arguments = arguments;
            Expected = expected;
            Line = line;
        }
    }

    /// <summary>
    /// Replays recorded calls: each recorded input runs through the original body and the
    /// replacement, and both results must equal the recorded result.
    /// </summary>
    public static class ReplacementReplay
    {
        /// <summary>
        /// Replays a log written in record mode. The target assemblies must be loaded in this
        /// domain, rewritten or not. Returns UTF-8 lines <c>id, replayed, mismatches, skipped</c>.
        /// A replay with any mismatch also reports the first differing line number.
        /// </summary>
        public static byte[] Run(byte[] pathUtf8)
        {
            return Encoding.UTF8.GetBytes(Run(Encoding.UTF8.GetString(pathUtf8)));
        }

        /// <summary>Replays the log at <paramref name="path"/>.</summary>
        public static string Run(string path)
        {
            var stats = new SortedDictionary<string, long[]>(StringComparer.Ordinal);
            var firstMismatch = new Dictionary<string, long>(StringComparer.Ordinal);
            foreach (var call in Load(path, stats))
            {
                var counts = stats[call.Target.Id];
                var fromOriginal = Invoke(call.Original, (object[])call.Arguments.Clone());
                var fromReplacement = Invoke(call.Target.Replacement, (object[])call.Arguments.Clone());
                counts[0]++;
                if (!ReplacementValues.Same(call.Expected, fromOriginal) || !ReplacementValues.Same(fromOriginal, fromReplacement))
                {
                    counts[1]++;
                    if (!firstMismatch.ContainsKey(call.Target.Id))
                        firstMismatch.Add(call.Target.Id, call.Line);
                }
            }
            var report = new StringBuilder();
            foreach (var entry in stats)
            {
                report.Append(entry.Key).Append('\t').Append(entry.Value[0]).Append('\t')
                    .Append(entry.Value[1]).Append('\t').Append(entry.Value[2]);
                long first;
                if (firstMismatch.TryGetValue(entry.Key, out first))
                    report.Append("\tfirst mismatch on line ").Append(first);
                report.Append('\n');
            }
            return report.ToString();
        }

        /// <summary>
        /// Reads the replayable calls of a record-mode log. <paramref name="stats"/> gets an entry
        /// per id whose third counter holds the lines that cannot be replayed.
        /// </summary>
        public static List<RecordedCall> Load(string path, IDictionary<string, long[]> stats)
        {
            var targets = new Dictionary<string, ReplacementTarget>(StringComparer.Ordinal);
            foreach (var target in MethodReplacement.Targets())
                targets[target.Id] = target;
            var originals = new Dictionary<string, MethodInfo>(StringComparer.Ordinal);
            var calls = new List<RecordedCall>();
            long row = 0;
            using (var reader = new StreamReader(path, new UTF8Encoding(false, true)))
            {
                string line;
                while ((line = reader.ReadLine()) != null)
                {
                    row++;
                    var fields = line.Split('\t');
                    if (fields.Length < 4 || fields[0] != "=")
                        continue;
                    ReplacementTarget target;
                    if (!targets.TryGetValue(fields[1], out target))
                        throw new InvalidOperationException("Recorded replacement " + fields[1] + " is not registered.");
                    long[] counts;
                    if (!stats.TryGetValue(target.Id, out counts))
                        stats.Add(target.Id, counts = new long[3]);
                    MethodInfo original;
                    if (!originals.TryGetValue(target.Id, out original))
                        originals.Add(target.Id, original = FindOriginal(target));
                    var parameters = original.GetParameters();
                    if (!original.IsStatic || fields.Length != parameters.Length + 4 || fields[fields.Length - 2] != "=>")
                    {
                        counts[2]++;
                        continue;
                    }
                    try
                    {
                        var arguments = new object[parameters.Length];
                        for (int index = 0; index < parameters.Length; index++)
                            arguments[index] = ReplacementValues.Decode(fields[index + 2], parameters[index].ParameterType);
                        var expected = ReplacementValues.Decode(fields[fields.Length - 1], original.ReturnType);
                        calls.Add(new RecordedCall(target, original, arguments, expected, row));
                    }
                    catch (FormatException)
                    {
                        counts[2]++;
                    }
                }
            }
            return calls;
        }
        private static object Invoke(MethodInfo method, object[] arguments)
        {
            try
            {
                return method.Invoke(null, arguments);
            }
            catch (TargetInvocationException error)
            {
                return "exception " + error.InnerException.GetType().FullName;
            }
        }

        private static MethodInfo FindOriginal(ReplacementTarget target)
        {
            Assembly assembly = null;
            foreach (var candidate in AppDomain.CurrentDomain.GetAssemblies())
                if (candidate.GetName().Name == target.Assembly)
                    assembly = candidate;
            if (assembly == null)
                throw new InvalidOperationException("Assembly " + target.Assembly + " is not loaded.");
            var type = assembly.GetType(target.Type.Replace('/', '+'), true);
            const BindingFlags all = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static | BindingFlags.Instance | BindingFlags.DeclaredOnly;
            MethodInfo plain = null;
            foreach (var method in type.GetMethods(all))
            {
                if (method.Name == target.Method + MethodReplacement.OriginalSuffix && Matches(method, target))
                    return method;
                if (method.Name == target.Method && Matches(method, target))
                    plain = method;
            }
            if (plain == null)
                throw new InvalidOperationException("Method for replacement " + target.Id + " is not loaded.");
            return plain;
        }

        private static bool Matches(MethodInfo method, ReplacementTarget target)
        {
            var text = new StringBuilder(method.ReturnType.FullName).Append('(');
            var parameters = method.GetParameters();
            for (int index = 0; index < parameters.Length; index++)
            {
                if (index != 0)
                    text.Append(',');
                text.Append(parameters[index].ParameterType.FullName);
            }
            return text.Append(')').ToString().Replace('+', '/') == target.Signature;
        }
    }
}
