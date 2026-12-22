using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace OpenHood.Compat
{
    // Counts how often an object's script ended and was started again, by
    // class and by the way it ended. The first case of each pair has its own
    // line. A script that loops for ever can only return after a reset.
    internal static class ScriptRestarts
    {
        private static readonly SortedDictionary<string, long> counts =
            new SortedDictionary<string, long>(StringComparer.Ordinal);
        private static long total;
        private static long reported;

        internal static void Record(object owner, ulong id, long tick, string end)
        {
            string key = ScriptName(owner) + " " + end;
            lock (counts)
            {
                ++total;
                long count;
                counts.TryGetValue(key, out count);
                counts[key] = count + 1;
                if (count != 0)
                    return;
            }
            BootTrace.Stage("SCRIPT_RESTART first " + key + ", task " + id.ToString("X16")
                + ", tick " + tick.ToString(CultureInfo.InvariantCulture));
        }

        // The totals so far, or null when nothing was added since the last call.
        internal static string TakeSummary()
        {
            lock (counts)
            {
                if (total == reported)
                    return null;
                reported = total;
                var line = new StringBuilder("SCRIPT_RESTART total ").Append(total);
                foreach (var pair in counts)
                    line.Append("; ").Append(pair.Key).Append(' ').Append(pair.Value);
                return line.ToString();
            }
        }

        // A proxy names the object it runs. A standalone task is its own script.
        internal static string ScriptName(object owner)
        {
            var target = owner.GetType().GetProperty("Target");
            object script = target == null ? null : target.GetValue(owner, null);
            return (script ?? owner).GetType().FullName;
        }
    }
}
