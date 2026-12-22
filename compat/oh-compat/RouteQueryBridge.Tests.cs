using System;
using System.IO;
using System.Reflection;

public static class RouteQueryBridgeTests
{
    private const ulong actor = 0xf100000012345678UL;
    private static object[] received;
    private static int calls;

    private static bool OffPath(object[] args)
    {
        received = args;
        calls++;
        return true;
    }

    private static bool Broken(object[] args)
    {
        throw new InvalidOperationException("off path fixture");
    }

    private static readonly Assembly compat = Assembly.Load("oh-compat");

    private static MethodInfo Method(string type, string name)
    {
        return compat.GetType("OpenHood.Compat." + type, true).GetMethod(name,
            BindingFlags.NonPublic | BindingFlags.Static);
    }

    private static void Register(uint id, string handler)
    {
        IntPtr type = System.Runtime.InteropServices.Marshal.StringToHGlobalUni("RouteQueryBridgeTests");
        IntPtr name = System.Runtime.InteropServices.Marshal.StringToHGlobalUni(handler);
        Method("WorldEventBridge", "Register").Invoke(null, new object[] { 0u, id, type, name });
        System.Runtime.InteropServices.Marshal.FreeHGlobal(type);
        System.Runtime.InteropServices.Marshal.FreeHGlobal(name);
    }

    private static string Errors(Action action)
    {
        var stderr = Console.Error;
        using (var report = new StringWriter())
        {
            Console.SetError(report);
            try { action(); }
            finally { Console.SetError(stderr); }
            return report.ToString();
        }
    }

    private static void Main()
    {
        Action offPath = () => Method("RouteQueryBridge", "ReportOffPath").Invoke(null, new object[] { actor });
        Check(Errors(offPath) == "" && calls == 0, "no handler, no event");
        Register(58, "OffPath");
        offPath();
        Check(calls == 1 && received.Length == 2, "one array without obstacles");
        Check((ulong)received[0] == actor && (bool)received[1], "the router and a forced replan");
        Register(58, "Broken");
        Check(Errors(offPath).Contains("off path fixture"), "a script failure is reported and stays inside");
    }

    private static void Check(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
