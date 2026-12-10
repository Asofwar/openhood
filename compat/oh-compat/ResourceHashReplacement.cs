using System;
using System.Reflection;

namespace OpenHood.Compat.Replacements
{
    /// <summary>
    /// FNV-1 name hashes over UTF-16 code units folded through the game's lower-case table.
    /// Spec: docs/perf/replacements/ResourceUtils.HashString64.md.
    /// </summary>
    public static class ResourceHashReplacement
    {
        private const ulong Offset64 = 14695981039346656037UL;
        private const ulong Prime64 = 1099511628211UL;
        private const uint Offset32 = 2166136261U;
        private const uint Prime32 = 16777619U;

        private static byte[] table;

        /// <summary>
        /// 64-bit hash. Throws <see cref="NullReferenceException"/> for null and
        /// <see cref="IndexOutOfRangeException"/> for a code unit outside the table, as the original does.
        /// </summary>
        public static ulong HashString64(string str)
        {
            var lower = table ?? Table();
            int length = str.Length;
            ulong hash = Offset64;
            for (int index = 0; index < length; index++)
                hash = unchecked(hash * Prime64) ^ lower[str[index]];
            return hash;
        }

        /// <summary>32-bit hash with the same rules as <see cref="HashString64"/>.</summary>
        public static uint HashString32(string str)
        {
            var lower = table ?? Table();
            int length = str.Length;
            uint hash = Offset32;
            for (int index = 0; index < length; index++)
                hash = unchecked(hash * Prime32) ^ lower[str[index]];
            return hash;
        }

        /// <summary>
        /// Uses the game's own public table, so its contents stay authoritative. When the game
        /// assembly is not loaded (synthetic tests), falls back to Latin-1 lower case without
        /// culture: A-Z and U+00C0-U+00DE except U+00D7 move up by 32.
        /// </summary>
        private static byte[] Table()
        {
            byte[] found = null;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (assembly.GetName().Name != "SimIFace")
                    continue;
                var type = assembly.GetType("Sims3.SimIFace.ResourceUtils", false);
                var field = type == null ? null : type.GetField("kLCAlphabets", BindingFlags.Public | BindingFlags.Static);
                found = field == null ? null : field.GetValue(null) as byte[];
            }
            if (found == null || found.Length != 256)
                found = Latin1Lower();
            table = found;
            return found;
        }

        /// <summary>The documented contents of the game's lower-case table.</summary>
        public static byte[] Latin1Lower()
        {
            var lower = new byte[256];
            for (int code = 0; code < 256; code++)
            {
                bool upper = (code >= 'A' && code <= 'Z') || (code >= 0xC0 && code <= 0xDE && code != 0xD7);
                lower[code] = (byte)(upper ? code + 32 : code);
            }
            return lower;
        }
    }
}
