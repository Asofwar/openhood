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

    private static bool turnAnswer;

    private static bool Turn(ulong router, ulong target, float x, float y, float z, float ox, float oy, float oz,
        float n, ulong[] ignored, ulong[] turnIgnored, bool whole)
    {
        Check(router == actor && target == 5, "actor and target");
        Check(x == 1 && y == 2 && z == 3 && ox == 4 && oy == 5 && oz == 6 && n == 7, "position and rotation");
        Check(ignored.Length == 2 && ignored[0] == ulong.MaxValue && ignored[1] == 9, "objects ignored by the route");
        Check(turnIgnored.Length == 0 && whole, "no objects ignored by the turn");
        calls++;
        return turnAnswer;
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

        var pose = System.Runtime.InteropServices.GCHandle.Alloc(new float[] { 1, 2, 3, 4, 5, 6, 7 },
            System.Runtime.InteropServices.GCHandleType.Pinned);
        var list = System.Runtime.InteropServices.GCHandle.Alloc(new ulong[] { ulong.MaxValue, 9 },
            System.Runtime.InteropServices.GCHandleType.Pinned);
        Func<int> ask = () => (int)Method("RouteQueryBridge", "AllowTurn").Invoke(null, new object[] { actor, 5UL,
            pose.AddrOfPinnedObject(), list.AddrOfPinnedObject(), 2u, IntPtr.Zero, 0u, 1u });
        calls = 0;
        Check(ask() == 1 && calls == 0, "without a handler the turn is allowed");
        Register(60, "Turn");
        Check(ask() == 0 && calls == 1, "a refusal is passed on");
        turnAnswer = true;
        Check(ask() == 1 && calls == 2, "a permission is passed on");
        Register(60, "Broken");
        Check(Errors(() => Check(ask() == 1, "a broken handler does not forbid")).Contains("Final turn query failed"),
            "the failure is reported");
        pose.Free();
        list.Free();
    }

    private static void Check(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
