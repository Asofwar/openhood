using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

public static class WorldEventBridgeTests
{
    private static readonly Type Bridge = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.WorldEventBridge", true);
    private static int calls;
    private static ulong last;

    private static void OnEffectFinished(ulong effect)
    {
        ++calls;
        last = effect;
        if (effect == 7) throw new InvalidOperationException("A handler that fails.");
    }

    private static bool ShouldDoorBeVisible(ulong door)
    {
        return door == 8;
    }

    private static bool FailingQuestion(ulong door)
    {
        throw new InvalidOperationException("A question that fails.");
    }

    private static int DepreciatedValue(ulong guid)
    {
        return (int)guid + 1;
    }

    private static void Register(uint id, string method)
    {
        IntPtr type = Marshal.StringToHGlobalUni("WorldEventBridgeTests, oh-compat-tests");
        IntPtr name = Marshal.StringToHGlobalUni(method);
        try
        {
            Invoke("Register", 0u, id, type, name);
        }
        finally
        {
            Marshal.FreeHGlobal(type);
            Marshal.FreeHGlobal(name);
        }
    }

    private static void ExpectAnswer(uint id, ulong guid, int status, int result)
    {
        var args = new object[] { id, guid, 5 };
        object got = Bridge.GetMethod("Query", BindingFlags.NonPublic | BindingFlags.Static).Invoke(null, args);
        if ((int)got != status || (int)args[2] != result)
            throw new InvalidOperationException("Event " + id + " answered " + got + " with " + args[2] + ".");
    }

    private static void Invoke(string name, params object[] args)
    {
        var method = Bridge.GetMethod(name, BindingFlags.NonPublic | BindingFlags.Static);
        if (method == null) throw new MissingMethodException(Bridge.FullName, name);
        method.Invoke(null, args);
    }

    private static void Expect(int count, ulong effect)
    {
        if (calls != count || last != effect)
            throw new InvalidOperationException("Got " + calls + " ends, the last of " + last + ".");
    }

    public static int Main()
    {
        const ulong effect = 0xFEDCBA9876543210;
        Invoke("DeliverEffectFinished", effect);
        Expect(0, 0);
        IntPtr type = Marshal.StringToHGlobalUni("WorldEventBridgeTests, oh-compat-tests");
        IntPtr method = Marshal.StringToHGlobalUni("OnEffectFinished");
        try
        {
            Invoke("Register", 3u, 0u, type, method);
        }
        finally
        {
            // The bridge keeps names, never the caller's pointers.
            Marshal.FreeHGlobal(type);
            Marshal.FreeHGlobal(method);
        }
        Invoke("DeliverEffectFinished", effect);
        Expect(1, effect);
        // A failing handler must not unwind into the native caller.
        Invoke("DeliverEffectFinished", 7ul);
        Expect(2, 7);
        // A question without a handler has no answer; numbers and flags both reach the core.
        ExpectAnswer(69, 8, 0, 0);
        Register(69, "ShouldDoorBeVisible");
        Register(48, "DepreciatedValue");
        ExpectAnswer(69, 8, 1, 1);
        ExpectAnswer(69, 9, 1, 0);
        ExpectAnswer(48, 9, 1, 10);
        // A question that fails has no answer and does not unwind into the native caller.
        Register(69, "FailingQuestion");
        ExpectAnswer(69, 8, -2, 0);
        Console.WriteLine("World event bridge tests passed.");
        return 0;
    }
}
