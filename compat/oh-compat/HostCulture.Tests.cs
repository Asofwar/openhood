using System;
using System.Globalization;
using System.Threading;
using OpenHood.Compat;

public static class HostCultureTests
{
    public static int Main()
    {
        var russian = new CultureInfo("ru-RU");
        Thread.CurrentThread.CurrentCulture = russian;
        CultureInfo.DefaultThreadCurrentCulture = russian;
        float value;
        Require(!float.TryParse("0.5", out value), "the decimal comma locale rejects the original tuning text");

        Require(HostCulture.Apply(), "apply");
        Require(float.TryParse("0.5", out value) && value == 0.5f, "the host thread parses invariant numbers");
        Require((1.5f).ToString() == "1.5", "and formats them");

        bool thread = false;
        var worker = new Thread(() => thread = float.TryParse("0.25", out value) && value == 0.25f);
        worker.Start();
        worker.Join();
        Require(thread, "a thread created later uses the invariant culture");

        var task = System.Threading.Tasks.Task.Factory.StartNew(() =>
        {
            float parsed;
            return float.TryParse("2.75", out parsed) && parsed == 2.75f
                && CultureInfo.CurrentUICulture.Equals(CultureInfo.InvariantCulture);
        });
        Require(task.Result, "a pool task uses the invariant culture and UI culture");
        return 0;
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
