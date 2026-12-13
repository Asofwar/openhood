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

    private enum LookEvent { Aiming, Holding, Returning, Finished, Frustum, Limit }

    private static int Look(string method, uint task, object argument)
    {
        return (int)bridge.GetMethod(method, BindingFlags.NonPublic | BindingFlags.Static)
            .Invoke(null, new object[] { task, argument });
    }

    private static void BindLook(uint task, Action<LookEvent> callback)
    {
        IntPtr address = callback == null ? IntPtr.Zero : Marshal.GetIUnknownForObject(callback);
        try
        {
            if (Look("RegisterLook", task, address) != 1)
                throw new Exception("Look-at registration failed.");
        }
        finally
        {
            if (address != IntPtr.Zero)
                Marshal.Release(address);
        }
    }

    private static void TestLookEvents()
    {
        int n = 0;
        const uint first = 0x46ffffff;
        Action<LookEvent> once = e => { n += (int)e; BindLook(first, null); };
        Action<LookEvent> other = e => { n += (int)e * 10; };
        BindLook(first, once);
        BindLook(first - 1, other);
        GC.Collect();
        if (Look("DeliverLook", first, 3) != 1 || n != 3 ||
            Look("DeliverLook", first, 4) != 1 || n != 3 ||
            Look("DeliverLook", first - 1, 5) != 1 || n != 53)
            throw new Exception("A look event lost its enum type, handle or unregister request.");
        BindLook(first - 1, null);
        GC.KeepAlive(once);
        GC.KeepAlive(other);
    }

    public static int Main()
    {
        TestLookEvents();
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
