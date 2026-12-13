using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

internal static class CasModelBridgeTests
{
    private static readonly Type bridge = typeof(OpaqueReferenceMarshaler).Assembly.GetType(
        "OpenHood.Compat.CasModelBridge", true);

    private static object Call(string method, params object[] arguments)
    {
        return bridge.GetMethod(method, BindingFlags.NonPublic | BindingFlags.Static)
            .Invoke(null, arguments);
    }

    private static IntPtr Register(Action<ulong> callback)
    {
        IntPtr pointer = Marshal.GetIUnknownForObject(callback);
        try
        {
            return (IntPtr)Call("Retain", pointer);
        }
        finally
        {
            Marshal.Release(pointer);
        }
    }

    public static int Main()
    {
        ulong last = 0;
        const ulong actor = 0xfedcba9876543210UL;
        IntPtr first = Register(id => { last = id; });
        IntPtr second = Register(id => { last = 1; });
        GC.Collect();
        GC.WaitForPendingFinalizers();
        if (first == IntPtr.Zero || second == IntPtr.Zero || first == second)
            throw new Exception("Expected two independently rooted delegates.");
        if ((int)Call("Finish", second, actor, 0) != 1 || last != 0)
            throw new Exception("Cancelled model fired the ready callback.");
        if ((int)Call("Finish", first, actor, 1) != 1 || last != actor)
            throw new Exception("Model callback missed the original 64-bit owner.");
        if ((IntPtr)Call("Retain", IntPtr.Zero) != IntPtr.Zero)
            throw new Exception("Unexpected delegate for the immediate path.");
        Console.WriteLine("Model callback lifetime and cancellation passed.");
        return 0;
    }
}
