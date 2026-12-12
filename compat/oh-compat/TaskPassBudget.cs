using System;
using System.Globalization;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>Time limits for managed dispatch passes.</summary>
    /// <remarks>
    /// A pass may legitimately run long while a world loads, so slow passes
    /// are timed rather than failed. Two limits remain: a worker that keeps its
    /// permit past the hang limit is treated as deadlocked, and a pass that
    /// exceeds its overall budget is treated as a runaway dispatch loop.
    /// </remarks>
    public static class TaskPassBudget
    {
        /// <summary>Longest time one worker may keep its permit.</summary>
        public const int DefaultHangMillis = 60000;

        /// <summary>Overall budget for a pass driven by the running game.</summary>
        public const int DefaultLivePassMillis = 120000;

        /// <summary>Overall budget for world load, initialization and activation passes.</summary>
        public const int DefaultLoadPassMillis = 600000;

        /// <summary>Reads a positive millisecond count, or returns the fallback.</summary>
        public static int Parse(string value, int fallback)
        {
            int millis;
            return int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out millis)
                && millis > 0 ? millis : fallback;
        }

        /// <summary>Hang limit from <c>OPENHOOD_TASK_HANG_MS</c>.</summary>
        public static int HangMillis()
        {
            return Parse(Environment.GetEnvironmentVariable("OPENHOOD_TASK_HANG_MS"), DefaultHangMillis);
        }

        /// <summary>Live pass budget from <c>OPENHOOD_TASK_PASS_MS</c>.</summary>
        public static int LivePassMillis()
        {
            return Parse(Environment.GetEnvironmentVariable("OPENHOOD_TASK_PASS_MS"), DefaultLivePassMillis);
        }

        /// <summary>Load pass budget from <c>OPENHOOD_BOOT_TIMEOUT_MS</c>.</summary>
        public static int LoadPassMillis()
        {
            return Parse(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_TIMEOUT_MS"), DefaultLoadPassMillis);
        }

        /// <summary>How long to wait for one worker: the rest of the pass, capped by the hang limit.</summary>
        public static uint WorkerWait(long remainingPassMillis, int hangMillis)
        {
            return (uint)Math.Max(0L, Math.Min(remainingPassMillis, (long)hangMillis));
        }
    }

    /// <summary>Durations of managed dispatch passes.</summary>
    public sealed class TaskPassProfile
    {
        /// <summary>Passes at least this long are listed individually.</summary>
        public const long SlowPassMillis = 1000;

        /// <summary>Most slow passes kept for the summary.</summary>
        public const int SlowPassCapacity = 32;

        private readonly object sync = new object();
        private readonly StringBuilder slow = new StringBuilder();
        private long count;
        private long totalMillis;
        private long maxMillis;
        private long slowCount;

        /// <summary>Profile shared by every pass of the task bridge.</summary>
        public static readonly TaskPassProfile Shared = new TaskPassProfile();

        /// <summary>Number of recorded passes.</summary>
        public long Count { get { lock (sync) return count; } }

        /// <summary>Longest recorded pass.</summary>
        public long MaxMillis { get { lock (sync) return maxMillis; } }

        /// <summary>Number of passes at or above <see cref="SlowPassMillis"/>.</summary>
        public long SlowCount { get { lock (sync) return slowCount; } }

        /// <summary>Adds one finished or failed pass.</summary>
        public void Record(string kind, long through, int dispatched, long millis)
        {
            if (millis < 0)
                throw new ArgumentOutOfRangeException("millis");
            lock (sync)
            {
                count = checked(count + 1);
                totalMillis = checked(totalMillis + millis);
                maxMillis = Math.Max(maxMillis, millis);
                if (millis < SlowPassMillis)
                    return;
                slowCount = checked(slowCount + 1);
                if (slowCount <= SlowPassCapacity)
                    slow.Append(string.Format(CultureInfo.InvariantCulture,
                        "; {0} tick {1}: {2} ms, {3} tasks", kind, through, millis, dispatched));
            }
        }

        /// <summary>One line with the pass count, total, longest pass and slow passes.</summary>
        public string Summary()
        {
            lock (sync)
            {
                string text = string.Format(CultureInfo.InvariantCulture,
                    "managed task passes {0}, total {1} ms, longest {2} ms, slow {3}",
                    count, totalMillis, maxMillis, slowCount);
                if (slowCount > SlowPassCapacity)
                    text += string.Format(CultureInfo.InvariantCulture, " (first {0} listed)", SlowPassCapacity);
                return text + slow;
            }
        }
    }
}
