using System;
using System.Globalization;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>Time limits for managed dispatch passes.</summary>
    /// <remarks>
    /// A pass may legitimately run long while a world loads, so slow passes
    /// are timed rather than failed. Two limits remain. A worker that keeps its
    /// permit and uses no processor time for the hang limit is treated as
    /// deadlocked. A pass that keeps dispatching past its overall budget is
    /// treated as a runaway loop; one long turn is not a loop, so it uses up
    /// at most <see cref="TurnChargeMillis"/> of that budget.
    /// </remarks>
    public static class TaskPassBudget
    {
        /// <summary>Longest time one worker may keep its permit without working.</summary>
        public const int DefaultHangMillis = 60000;

        /// <summary>Time between two looks at a worker that keeps its permit.</summary>
        public const int LookMillis = 5000;

        /// <summary>Most of the pass budget that one turn of a worker uses up.</summary>
        public const int TurnChargeMillis = 1000;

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

        /// <summary>Waits until the running worker gives its permit back.</summary>
        /// <param name="hangMillis">Longest time without work.</param>
        /// <param name="wait">Waits so many milliseconds; zero while the permit is out.</param>
        /// <param name="worked">Processor time of the worker in any unit, negative when unknown.</param>
        /// <param name="clock">Milliseconds since any fixed moment.</param>
        /// <param name="working">Told the length of a turn that is still at work, once per hang limit.</param>
        /// <returns>The last answer of <paramref name="wait"/>: zero for a deadlocked worker.</returns>
        /// <remarks>
        /// A computer that is slow or busy with other programs only makes a
        /// turn longer. The worker of a deadlock waits, and a waiting thread
        /// gets no processor time at all.
        /// </remarks>
        public static int AwaitWorker(int hangMillis, Func<uint, int> wait, Func<long> worked, Func<long> clock,
            Action<long> working)
        {
            long began = clock();
            long active = began;
            long told = began;
            long before = -1;
            while (true)
            {
                long silent = clock() - active;
                int idle = wait((uint)Math.Max(0L, Math.Min((long)LookMillis, hangMillis - silent)));
                if (idle != 0)
                    return idle;
                long now = clock();
                long time = worked();
                if (time > before)
                {
                    before = time;
                    active = now;
                }
                else if (now - active >= hangMillis)
                    return 0;
                if (now - told >= hangMillis)
                {
                    told = now;
                    working(now - began);
                }
            }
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
