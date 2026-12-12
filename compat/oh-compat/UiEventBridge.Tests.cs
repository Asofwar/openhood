using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

public static class UiEventBridgeTests
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Position
    {
        public float X, Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Edges
    {
        public Position Start, End;
    }

    private static readonly Type Bridge = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.UiEventBridge", true);

    private static object Invoke(string name, params object[] args)
    {
        var method = Bridge.GetMethod(name, BindingFlags.NonPublic | BindingFlags.Static);
        if (method == null)
            throw new MissingMethodException(Bridge.FullName, name);
        return method.Invoke(null, args);
    }

    private static void Exercise<T>(Action<T> set, Array bytes, ushort kind)
    {
        IntPtr proxy = Marshal.GetIUnknownForObject(set);
        IntPtr token;
        try
        {
            token = (IntPtr)Invoke("RetainProperties", IntPtr.Zero, proxy);
        }
        finally
        {
            Marshal.Release(proxy);
        }
        if (token == IntPtr.Zero)
            throw new InvalidOperationException("UI property delegate was not retained.");
        GC.Collect();
        GC.WaitForPendingFinalizers();
        var data = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        try
        {
            int length = Buffer.ByteLength(bytes);
            if ((int)Invoke("ApplyProperty", token, 41u, 52u, kind, data.AddrOfPinnedObject(), length) != 1)
                throw new InvalidOperationException("Setter rejected its layout value.");
        }
        finally
        {
            data.Free();
            Invoke("ReleaseProperties", token);
        }
        if (OpaqueReferenceMarshaler.GetInstance(null).MarshalNativeToManaged(token) != null)
            throw new InvalidOperationException("Released UI property delegate is still rooted.");
    }

    public static int Main()
    {
        bool flag = false;
        sbyte narrow = 0;
        short medium = 0;
        long wide = 0;
        byte smallCount = 0;
        ushort mediumCount = 0;
        ulong largeCount = 0;
        uint count = 0;
        int offset = 0;
        float amount = 0;
        string caption = null;
        Edges bounds = new Edges();
        Position size = new Position();
        Exercise<bool>(value => flag = value, new[] { 1 }, 2);
        Exercise<sbyte>(value => narrow = value, new sbyte[] { -13 }, 3);
        Exercise<short>(value => medium = value, new short[] { -3021 }, 4);
        Exercise<long>(value => wide = value, new[] { -0x123456789L }, 6);
        Exercise<byte>(value => smallCount = value, new byte[] { 231 }, 7);
        Exercise<ushort>(value => mediumCount = value, new ushort[] { 54321 }, 8);
        Exercise<ulong>(value => largeCount = value, new[] { 0xf123456789abcdefUL }, 10);
        Exercise<uint>(value => count = value, new[] { 0xf1234567u }, 9);
        Exercise<int>(value => offset = value, new[] { -5 }, 5);
        Exercise<float>(value => amount = value, new[] { 3.25f }, 11);
        Exercise<string>(value => caption = value, "A\0\u2603".ToCharArray(), 18);
        Exercise<Edges>(value => bounds = value, new[] { 1.5f, -2f, 3f, 0.5f }, 16);
        Exercise<Position>(value => size = value, new[] { 4f, 7.5f }, 17);
        if (!flag || count != 0xf1234567u || offset != -5 || amount != 3.25f || caption != "A\0\u2603"
            || narrow != -13 || medium != -3021 || wide != -0x123456789L
            || smallCount != 231 || mediumCount != 54321 || largeCount != 0xf123456789abcdefUL
            || bounds.Start.X != 1.5f || bounds.Start.Y != -2f || bounds.End.X != 3f || bounds.End.Y != 0.5f
            || size.X != 4f || size.Y != 7.5f)
            throw new InvalidOperationException("Layout callback changed the type or value.");
        return 0;
    }
}
