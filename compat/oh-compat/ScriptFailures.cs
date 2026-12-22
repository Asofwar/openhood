using System;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using System.Text;

namespace OpenHood.Compat
{
    // Totals by key for one kind of trace line. Callers hold their own lock.
    internal sealed class ScriptTally
    {
        private readonly SortedDictionary<string, long> counts =
            new SortedDictionary<string, long>(StringComparer.Ordinal);
        private readonly string name;
        private long total;
        private long reported;

        internal ScriptTally(string name)
        {
            this.name = name;
        }

        // Returns how often this key occurred, this time included.
        internal long Add(string key)
        {
            ++total;
            long count;
            counts.TryGetValue(key, out count);
            counts[key] = count + 1;
            return count + 1;
        }

        internal int Keys { get { return counts.Count; } }

        // Null when nothing was added since the last call.
        internal string TakeSummary()
        {
            if (total == reported)
                return null;
            reported = total;
            return Summary();
        }

        internal string Summary()
        {
            var line = new StringBuilder(name).Append(" total ").Append(total);
            foreach (var pair in counts)
                line.Append("; ").Append(pair.Key).Append(' ').Append(pair.Value);
            return line.ToString();
        }
    }

    // Errors that left an object's script or a script function that native
    // code called. The original resets the object and plays on, so a live
    // session does too. A measured run reads the report and counts as failed.
    internal static class ScriptFailures
    {
        // Pairs of place and error with a full first line, and with a first line at all.
        private const int DetailedPairs = 20;
        private const int NamedPairs = 1000;
        private static readonly object gate = new object();
        private static ScriptTally tally = new ScriptTally("SCRIPT_TASK_FAILED");
        private static ScriptTally yields = new ScriptTally("SCRIPT_EVENT_YIELD");
        private static string first;

        // Errors before the session keep their lines in the log. The count and
        // the report of a measured run begin here.
        internal static void StartSession()
        {
            string before;
            lock (gate)
            {
                before = first == null ? null : tally.Summary();
                tally = new ScriptTally("SCRIPT_TASK_FAILED");
                yields = new ScriptTally("SCRIPT_EVENT_YIELD");
                first = null;
            }
            if (before != null)
                BootTrace.Stage("While loading, not counted for the session: " + before);
        }

        /// <summary>
        /// A state machine event reaches the script outside of any task when no
        /// task waits for it. A handler that waits there, such as a fade with
        /// yield, is refused by the check of the game's own Simulator class.
        /// The original keeps the error text, drops the rest of the handler and plays
        /// on. This is its normal course, so it is named and not counted.
        /// </summary>
        internal static bool NoteEventYield(uint type, uint subtype, uint id, Exception error)
        {
            Exception cause = error.GetBaseException();
            if (!(error is TargetInvocationException) || cause.GetType() != typeof(Exception)
                || !cause.Message.StartsWith("Attempting to yield in a non-yielding context", StringComparison.Ordinal))
                return false;
            var path = new List<string>();
            foreach (var frame in new System.Diagnostics.StackTrace(cause).GetFrames() ?? new System.Diagnostics.StackFrame[0])
            {
                var method = frame.GetMethod();
                if (method == null || method.DeclaringType == null
                    || method.DeclaringType.FullName == "Sims3.SimIFace.Simulator")
                    continue;
                path.Add(method.DeclaringType.FullName + "." + method.Name);
                if (path.Count == 6)
                    break;
            }
            string key = "event " + type + "/" + subtype + " id " + id + " in " + (path.Count == 0 ? "unknown" : path[0]);
            long count;
            lock (gate)
                count = yields.Add(key);
            if ((count & (count - 1)) == 0)
                BootTrace.Stage("SCRIPT_EVENT_YIELD " + key + ", number " + count.ToString(CultureInfo.InvariantCulture)
                    + ": the handler waits outside of a task and ends here, as in the original; at "
                    + string.Join(" < ", path.ToArray()));
            return true;
        }

        internal static string TakeYields()
        {
            lock (gate)
                return yields.TakeSummary();
        }

        internal static void Record(object owner, ulong id, long tick, Exception error)
        {
            RecordAs(ScriptRestarts.ScriptName(owner), id, tick, error);
        }

        internal static void RecordAs(string script, ulong id, long tick, Exception error)
        {
            Exception cause = error.GetBaseException();
            string key = script + " " + cause.GetType().FullName;
            string place = key + ", object " + id.ToString("X16")
                + ", tick " + tick.ToString(CultureInfo.InvariantCulture);
            string line = null;
            lock (gate)
            {
                long count = tally.Add(key);
                if (count == 1 && tally.Keys <= NamedPairs)
                    line = "SCRIPT_TASK_FAILED first " + place + ": "
                        + OneLine(cause.GetType().FullName + ": " + cause.Message
                            + (tally.Keys <= DetailedPairs ? "\n" + cause.StackTrace : string.Empty));
                // A script can fail on every tick. The total has the full count.
                else if (count > 1 && (count & (count - 1)) == 0)
                    line = "SCRIPT_TASK_FAILED again " + place + ", number "
                        + count.ToString(CultureInfo.InvariantCulture);
                if (first == null)
                    first = line;
            }
            if (line != null)
                BootTrace.Stage(line);
        }

        internal static string TakeSummary()
        {
            lock (gate)
                return tally.TakeSummary();
        }

        // Empty when no script failed. Otherwise the first failure in full,
        // then the count and the list.
        internal static string Report()
        {
            lock (gate)
                return first == null ? string.Empty : first + "\n" + tally.Summary();
        }

        private static string OneLine(string text)
        {
            return string.Join(" | ", text.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries));
        }
    }
}
