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
        Console.WriteLine("World event bridge tests passed.");
        return 0;
    }
}
