using System;
using OpenHood.Compat;

public static class TaskPassBudgetTests
{
    public static int Main()
    {
        Require(TaskPassBudget.Parse("250", 7) == 250, "positive millisecond count");
        Require(TaskPassBudget.Parse(null, 7) == 7 && TaskPassBudget.Parse("", 7) == 7, "unset limit");
        Require(TaskPassBudget.Parse("0", 7) == 7 && TaskPassBudget.Parse("-5", 7) == 7, "non-positive limit");
        Require(TaskPassBudget.Parse(" 9", 7) == 7 && TaskPassBudget.Parse("9ms", 7) == 7
            && TaskPassBudget.Parse("99999999999", 7) == 7, "malformed limit");
        Require(TaskPassBudget.DefaultLoadPassMillis > TaskPassBudget.DefaultLivePassMillis
            && TaskPassBudget.DefaultLivePassMillis > TaskPassBudget.DefaultHangMillis
            && TaskPassBudget.DefaultHangMillis > 5000, "load passes get the largest budget");

        Environment.SetEnvironmentVariable("OPENHOOD_TASK_HANG_MS", "1500");
        Environment.SetEnvironmentVariable("OPENHOOD_TASK_PASS_MS", "2500");
        Environment.SetEnvironmentVariable("OPENHOOD_BOOT_TIMEOUT_MS", "3500");
        Require(TaskPassBudget.HangMillis() == 1500 && TaskPassBudget.LivePassMillis() == 2500
            && TaskPassBudget.LoadPassMillis() == 3500, "limits come from the environment");
        Environment.SetEnvironmentVariable("OPENHOOD_TASK_HANG_MS", null);
        Environment.SetEnvironmentVariable("OPENHOOD_TASK_PASS_MS", null);
        Environment.SetEnvironmentVariable("OPENHOOD_BOOT_TIMEOUT_MS", null);
        Require(TaskPassBudget.HangMillis() == TaskPassBudget.DefaultHangMillis
            && TaskPassBudget.LivePassMillis() == TaskPassBudget.DefaultLivePassMillis
            && TaskPassBudget.LoadPassMillis() == TaskPassBudget.DefaultLoadPassMillis, "defaults");

        AwaitWorker();

        var profile = new TaskPassProfile();
        Require(profile.Summary() == "managed task passes 0, total 0 ms, longest 0 ms, slow 0", "empty profile");
        profile.Record("live", 3, 2, 40);
        profile.Record("load", 0, 17, 12000);
        Require(profile.Count == 2 && profile.MaxMillis == 12000 && profile.SlowCount == 1, "slow pass is counted, not failed");
        Require(profile.Summary() == "managed task passes 2, total 12040 ms, longest 12000 ms, slow 1; load tick 0: 12000 ms, 17 tasks",
            "slow passes are listed with their tick and task count");
        for (int i = 0; i < TaskPassProfile.SlowPassCapacity + 5; ++i)
            profile.Record("live", i, 1, TaskPassProfile.SlowPassMillis);
        string summary = profile.Summary();
        Require(profile.SlowCount == TaskPassProfile.SlowPassCapacity + 6
            && summary.Contains("(first " + TaskPassProfile.SlowPassCapacity + " listed)")
            && summary.Split(';').Length == TaskPassProfile.SlowPassCapacity + 1, "the slow pass list is bounded");
        Require(Throws(() => profile.Record("live", 0, 0, -1)), "negative duration");
        return 0;
    }

    // A worker that keeps its permit until `end`. It gets one millisecond of
    // processor time per second until it blocks.
    private static int Turn(long end, long blocked, bool measured, out long now, out string told)
    {
        long clock = 1000;
        long start = clock;
        var reports = new System.Text.StringBuilder();
        int idle = TaskPassBudget.AwaitWorker(60000,
            millis =>
            {
                clock += Math.Min((long)millis, start + end - clock);
                return clock - start >= end ? 1 : 0;
            },
            () => measured ? Math.Min(clock - start, blocked) / 1000 : -1,
            () => clock,
            millis => reports.Append(millis).Append(' '));
        now = clock - start;
        told = reports.ToString();
        return idle;
    }

    private static void AwaitWorker()
    {
        long now;
        string told;
        Require(Turn(400, 400, true, out now, out told) == 1 && now == 400 && told == "", "a short turn");
        Require(Turn(200000, 200000, true, out now, out told) == 1 && now == 200000,
            "a turn that works past the hang limit on a slow computer goes on");
        Require(told == "60000 120000 180000 ", "and is reported once per hang limit");
        Require(Turn(long.MaxValue / 2, 0, true, out now, out told) == 0 && now >= 60000 && now <= 65000,
            "a worker that never works is reported after the hang limit");
        Require(Turn(long.MaxValue / 2, 100000, true, out now, out told) == 0 && now >= 160000 && now <= 165000,
            "and one that blocks later, a hang limit after its last work");
        Require(Turn(long.MaxValue / 2, 0, false, out now, out told) == 0 && now == 60000,
            "a worker without a measured time has the hang limit alone");
    }

    private static bool Throws(Action action)
    {
        try { action(); return false; }
        catch (ArgumentOutOfRangeException) { return true; }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
