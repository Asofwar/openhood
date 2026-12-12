using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

internal static class AnimationPlaybackTests
{
    private static readonly Type bridge = typeof(OpaqueReferenceMarshaler).Assembly.GetType(
        "OpenHood.Compat.AnimationPlaybackBridge", true);

    private static int Invoke(string method, object argument)
    {
        return (int)bridge.GetMethod(method, BindingFlags.NonPublic | BindingFlags.Static)
            .Invoke(null, new object[] { argument });
    }

    private static void Bind(Action<ulong> callback)
    {
        IntPtr address = callback == null ? IntPtr.Zero : Marshal.GetIUnknownForObject(callback);
        try
        {
            if (Invoke("Register", address) != 1)
                throw new Exception("Animation registration failed.");
        }
        finally
        {
            if (address != IntPtr.Zero)
                Marshal.Release(address);
        }
    }

    public static int Main()
    {
        const ulong owner = 0xfedcba9876543210;
        ulong last = 0;
        int count = 0;
        Bind(id => { last = id; count++; });
        GC.Collect();
        if (Invoke("Deliver", owner) != 1 || last != owner || count != 1)
            throw new Exception("Lost the delegate or the high half of the owner.");
        Bind(id => { count += 2; Bind(null); });
        if (Invoke("Deliver", owner) != 1 || count != 3)
            throw new Exception("Replacement callback did not run.");
        if (Invoke("Deliver", owner) != 1 || count != 3)
            throw new Exception("A cleared delegate still ran.");
        Console.WriteLine("Animation callback registration passed.");
        return 0;
    }
}
