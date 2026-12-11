using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>
    /// MethodDef tokens of methods carrying a given attribute, listed by the host from the
    /// metadata of each image before it is loaded. Replacements use it to resolve only the
    /// marked methods instead of enumerating every type and method through reflection.
    /// </summary>
    public static class MarkedMethods
    {
        private static readonly object sync = new object();
        private static Dictionary<string, int[]> index = new Dictionary<string, int[]>(StringComparer.Ordinal);

        /// <summary>
        /// Replaces the index with UTF-8 lines <c>attribute full name\tassembly simple name\ttokens</c>,
        /// tokens as comma-separated hexadecimal MethodDef tokens in ascending order (may be empty).
        /// </summary>
        public static bool Set(byte[] manifest)
        {
            var next = new Dictionary<string, int[]>(StringComparer.Ordinal);
            using (var reader = new StringReader(new UTF8Encoding(false, true).GetString(manifest)))
            {
                string line;
                int row = 0;
                while ((line = reader.ReadLine()) != null)
                {
                    row++;
                    if (line.Length == 0)
                        continue;
                    var fields = line.Split('\t');
                    if (fields.Length != 3 || fields[0].Length == 0 || fields[1].Length == 0)
                        throw new FormatException("Invalid marked method entry on line " + row + ".");
                    var tokens = fields[2].Length == 0 ? new string[0] : fields[2].Split(',');
                    var values = new int[tokens.Length];
                    for (int position = 0; position < tokens.Length; position++)
                    {
                        if (!int.TryParse(tokens[position], NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out values[position])
                            || (values[position] & unchecked((int)0xff000000)) != 0x06000000
                            || (position > 0 && values[position] <= values[position - 1]))
                            throw new FormatException("Invalid marked method token on line " + row + ".");
                    }
                    string key = Key(fields[0], fields[1]);
                    if (next.ContainsKey(key))
                        throw new FormatException("Duplicate marked method entry on line " + row + ".");
                    next.Add(key, values);
                }
            }
            lock (sync)
                index = next;
            return true;
        }

        /// <summary>Finds the listed tokens; false when the host did not index this assembly.</summary>
        public static bool TryGet(string attribute, string assembly, out int[] tokens)
        {
            lock (sync)
                return index.TryGetValue(Key(attribute, assembly), out tokens);
        }

        private static string Key(string attribute, string assembly)
        {
            return attribute + "\t" + assembly;
        }
    }
}
