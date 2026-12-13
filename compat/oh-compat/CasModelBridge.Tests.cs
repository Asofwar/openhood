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
        last = 0;
        Action<ulong, object, int, bool> cleared = (id, result, type, reset) =>
        {
            if (result is bool && !(bool)result && type == 4 && !reset)
                last = id;
        };
        IntPtr pointer = Marshal.GetIUnknownForObject(cleared);
        try
        {
            if ((int)Call("Cleared", pointer, actor) != 1 || last != actor)
                throw new Exception("Wrong SimBuilder clear result type or task identity.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
        bool expected = true;
        Action<ulong, object, int, bool> init = (id, result, type, reset) =>
        {
            if (result is bool && (bool)result == expected && type == 4 && !reset)
                last = id;
        };
        pointer = Marshal.GetIUnknownForObject(init);
        try
        {
            for (int value = 1; value >= 0; value--)
            {
                last = 0;
                expected = value != 0;
                if ((int)Call("DeliverBoolean", pointer, actor, value) != 1 || last != actor)
                    throw new Exception("Scene callback lost the original task or boxed Boolean.");
            }
            if ((int)Call("DeliverBoolean", IntPtr.Zero, actor, 0) != 0)
                throw new Exception("A missing scene callback must not report delivery.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
        Console.WriteLine("Model callback lifetime, cancellation, builder clear and scene initialization passed.");
        return 0;
    }
}
