using System;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;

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

    // Counts the resets that a script asked for, by class and by the place
    // where the original serves them. Resets of removed objects are not here.
    internal static class ScriptResets
    {
        private const int MaxLines = 200;
        private static readonly ScriptTally tally = new ScriptTally("SCRIPT_RESET");
        private static int lines;

        // Each served reset has a line, up to a limit, and each new kind one
        // beyond it. The totals count them all.
        internal static void Record(object owner, ulong id, long tick, string place, string requester)
        {
            string key = ScriptRestarts.ScriptName(owner) + " " + place + " by " + requester;
            long count;
            lock (tally)
            {
                count = tally.Add(key);
                if (++lines > MaxLines && count != 1)
                    return;
            }
            BootTrace.Stage("SCRIPT_RESET " + (count == 1 ? "first " : "again ") + key + ", object "
                + id.ToString("X16") + ", tick " + tick.ToString(CultureInfo.InvariantCulture));
        }

        // The game method behind the request: the first one on the stack that
        // does more than pass it on.
        internal static string Requester()
        {
            foreach (StackFrame frame in new StackTrace(false).GetFrames())
            {
                MethodBase method = frame.GetMethod();
                Type type = method == null ? null : method.DeclaringType;
                if (type == null || type.Assembly == typeof(ScriptResets).Assembly
                    || method.Name == "SetObjectToReset" || method.Name == "AddObjectToReset"
                    || method.Name == "SetResetState" || method.Name.StartsWith("ScriptProxy_", StringComparison.Ordinal)
                    || type.Namespace == "System.Runtime.CompilerServices")
                    continue;
                return type.FullName + "." + method.Name;
            }
            return "unknown";
        }

        internal static string TakeSummary()
        {
            lock (tally)
                return tally.TakeSummary();
        }
    }
}
