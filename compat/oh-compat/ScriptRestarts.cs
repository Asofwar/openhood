using System;
using System.Globalization;

namespace OpenHood.Compat
{
    // Counts how often an object's script ended and was started again, by
    // class and by the way it ended. The first case of each pair has its own
    // line. A script that loops for ever, such as a Sim's, returns after a
    // reset. One that returned in the tick of its start was only polling and
    // is counted apart.
    internal static class ScriptRestarts
    {
        private static readonly ScriptTally tally = new ScriptTally("SCRIPT_RESTART");
        private static readonly ScriptTally polls = new ScriptTally("SCRIPT_POLL");

        internal static void Record(object owner, ulong id, long tick, string end, bool polled)
        {
            string key = ScriptName(owner) + " " + end;
            lock (tally)
            {
                if (polled)
                {
                    polls.Add(ScriptName(owner));
                    return;
                }
                if (tally.Add(key) != 1)
                    return;
            }
            BootTrace.Stage("SCRIPT_RESTART first " + key + ", task " + id.ToString("X16")
                + ", tick " + tick.ToString(CultureInfo.InvariantCulture));
        }

        // The totals so far, or null when nothing was added since the last call.
        internal static string TakeSummary()
        {
            lock (tally)
                return tally.TakeSummary();
        }

        internal static string TakePolls()
        {
            lock (tally)
                return polls.TakeSummary();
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
