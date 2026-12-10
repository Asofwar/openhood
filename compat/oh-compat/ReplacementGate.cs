using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>
    /// Run-time state referenced by rewritten methods: one mode slot per installed
    /// replacement, call and mismatch counters, and the optional shadow/record log.
    /// </summary>
    public static class ReplacementGate
    {
        /// <summary>
        /// Mode of each installed replacement, indexed by slot. Rewritten methods read it on
        /// every call, so the array is replaced, never resized in place.
        /// </summary>
        public static int[] Modes = new int[0];

        private static readonly object sync = new object();
        private static readonly List<ReplacementTarget> slots = new List<ReplacementTarget>();
        private static long[] observed = new long[0];
        private static long[] mismatches = new long[0];
        private static long[] recorded = new long[0];
        private static TextWriter log;
        private static bool logOpened;
        private static long recordLimit = 100000;

        internal static int SlotCount
        {
            get { lock (sync) return slots.Count; }
        }

        internal static int Allocate(ReplacementTarget target, ReplacementMode mode)
        {
            lock (sync)
            {
                int slot = slots.Count;
                slots.Add(target);
                var modes = new int[slot + 1];
                Array.Copy(Modes, modes, slot);
                modes[slot] = (int)mode;
                Array.Resize(ref observed, slot + 1);
                Array.Resize(ref mismatches, slot + 1);
                Array.Resize(ref recorded, slot + 1);
                Modes = modes;
                return slot;
            }
        }

        /// <summary>
        /// Changes modes of installed replacements with the syntax of <see cref="MethodReplacement.Configure"/>.
        /// Ids that are not installed are ignored, so <c>all=off</c> works for any set.
        /// </summary>
        public static bool SetModes(byte[] configuration)
        {
            lock (sync)
            {
                var modes = MethodReplacement.Parse(new UTF8Encoding(false, true).GetString(configuration), slots, false);
                var next = (int[])Modes.Clone();
                for (int slot = 0; slot < slots.Count; slot++)
                {
                    ReplacementMode mode;
                    if (!modes.TryGetValue(slots[slot].Id, out mode))
                        continue;
                    if (mode >= ReplacementMode.Shadow && !slots[slot].Pure)
                        throw new FormatException("Replacement " + slots[slot].Id + " cannot run in "
                            + MethodReplacement.Name(mode) + " mode.");
                    next[slot] = (int)mode;
                }
                Modes = next;
                return true;
            }
        }

        /// <summary>
        /// Returns UTF-8 lines <c>id, mode, observed calls, mismatches, recorded calls</c>
        /// separated by tabs, one per installed replacement.
        /// </summary>
        public static byte[] Report()
        {
            lock (sync)
            {
                var text = new StringBuilder();
                for (int slot = 0; slot < slots.Count; slot++)
                {
                    text.Append(slots[slot].Id).Append('\t')
                        .Append(MethodReplacement.Name((ReplacementMode)Modes[slot])).Append('\t')
                        .Append(Interlocked.Read(ref observed[slot]).ToString(CultureInfo.InvariantCulture)).Append('\t')
                        .Append(Interlocked.Read(ref mismatches[slot]).ToString(CultureInfo.InvariantCulture)).Append('\t')
                        .Append(Interlocked.Read(ref recorded[slot]).ToString(CultureInfo.InvariantCulture)).Append('\n');
                }
                if (log != null)
                    log.Flush();
                return Encoding.UTF8.GetBytes(text.ToString());
            }
        }

        /// <summary>
        /// Returns UTF-8 diagnostic lines: images served from the rewrite cache in this process
        /// and how the scoring function replacement last found its methods.
        /// </summary>
        public static byte[] Diagnostics()
        {
            return Encoding.UTF8.GetBytes("cache-hits\t" + MethodReplacement.CacheHits + "\n"
                + "scoring-functions\t" + Replacements.ScoringFunctionsReplacement.LastRun + "\n");
        }

        /// <summary>Sends shadow mismatches and recorded calls to this writer instead of the configured file.</summary>
        public static void SetLog(TextWriter writer, long limitPerReplacement)
        {
            lock (sync)
            {
                log = writer;
                logOpened = true;
                recordLimit = limitPerReplacement;
            }
        }

        /// <summary>
        /// Called by rewritten methods in shadow and record modes after both bodies ran.
        /// Compares the results, logs a mismatch with its inputs, and returns the original result.
        /// </summary>
        public static T Observe<T>(int slot, int mode, T original, T replacement, object[] arguments)
        {
            Interlocked.Increment(ref observed[slot]);
            bool same = ReplacementValues.Same(original, replacement);
            if (!same)
            {
                Interlocked.Increment(ref mismatches[slot]);
                Write("!", slot, arguments, original, replacement);
            }
            else if (mode == (int)ReplacementMode.Record && Interlocked.Increment(ref recorded[slot]) <= recordLimit)
            {
                Write("=", slot, arguments, original, null);
            }
            return original;
        }

        private static void Write(string kind, int slot, object[] arguments, object original, object replacement)
        {
            var line = new StringBuilder(kind).Append('\t').Append(slots[slot].Id);
            foreach (var argument in arguments)
                line.Append('\t').Append(ReplacementValues.Encode(argument));
            line.Append('\t').Append("=>").Append('\t').Append(ReplacementValues.Encode(original));
            if (kind == "!")
                line.Append('\t').Append(ReplacementValues.Encode(replacement));
            lock (sync)
            {
                var writer = Log();
                if (writer != null)
                    writer.WriteLine(line.ToString());
            }
        }

        private static TextWriter Log()
        {
            if (logOpened)
                return log;
            logOpened = true;
            string path = Environment.GetEnvironmentVariable("OPENHOOD_REPLACEMENT_LOG");
            string limit = Environment.GetEnvironmentVariable("OPENHOOD_REPLACEMENT_RECORD_LIMIT");
            long parsed;
            if (!string.IsNullOrEmpty(limit) && long.TryParse(limit, NumberStyles.None, CultureInfo.InvariantCulture, out parsed))
                recordLimit = parsed;
            if (string.IsNullOrEmpty(path))
                return null;
            var writer = new StreamWriter(new FileStream(path, FileMode.Append, FileAccess.Write, FileShare.Read), new UTF8Encoding(false));
            writer.AutoFlush = true;
            log = TextWriter.Synchronized(writer);
            return log;
        }
    }
}
