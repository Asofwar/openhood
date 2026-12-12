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

        Require(TaskPassBudget.WorkerWait(90000, 60000) == 60000, "a worker wait stops at the hang limit");
        Require(TaskPassBudget.WorkerWait(400, 60000) == 400, "and at the rest of the pass");
        Require(TaskPassBudget.WorkerWait(-3, 60000) == 0, "an exhausted pass does not wait");
        Require(TaskPassBudget.WorkerWait(long.MaxValue, int.MaxValue) == int.MaxValue, "no overflow");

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
