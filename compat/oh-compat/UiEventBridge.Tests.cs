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
    private delegate Position GetPosition();

    private static void CheckGetter()
    {
        int calls = 0;
        GetPosition get = delegate { ++calls; return new Position { X = 4, Y = 7 }; };
        IntPtr pointer = Marshal.GetIUnknownForObject(get);
        IntPtr token;
        try
        {
            token = (IntPtr)Invoke("RetainProperties", pointer, IntPtr.Zero);
        }
        finally
        {
            Marshal.Release(pointer);
        }
        try
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            if ((int)Invoke("ReadProperty", token, 41u, 52u, (ushort)17) != 1 || calls != 1)
                throw new InvalidOperationException("The UI getter did not run once.");
        }
        finally
        {
            Invoke("ReleaseProperties", token);
        }
        if (OpaqueReferenceMarshaler.GetInstance(null).MarshalNativeToManaged(token) != null)
            throw new InvalidOperationException("Released UI getter is still rooted.");
    }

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

    private static bool CheckPointer(uint window, uint type, uint source, uint destination,
        int key, int second, int modifiers, float x, float y, float z, float w, ref bool result, string text)
    {
        if (window != 21 || destination != 21 || x != 3.5f || y != 2f || text != null || result != (type == 19))
            throw new InvalidOperationException("Incorrect pointer arguments.");
        if (type == 19)
            result = source == 21 && x < 4f;
        return type == 6 && key == 1002 && modifiers == 32;
    }

    private static void CheckDispatch()
    {
        const BindingFlags flags = BindingFlags.Static | BindingFlags.NonPublic;
        var callback = Bridge.GetField("processEvent", flags);
        callback.SetValue(null, typeof(UiEventBridgeTests).GetMethod("CheckPointer", flags));
        try
        {
            if ((int)Invoke("Dispatch", 21u, 19u, 21u, 21u, 0, 0, 0, 3.5f, 2f, 0f, 0f) != 2
                || (int)Invoke("Dispatch", 21u, 19u, 0u, 21u, 0, 0, 0, 3.5f, 2f, 0f, 0f) != 0
                || (int)Invoke("Dispatch", 21u, 6u, 0u, 21u, 1002, 1002, 32, 3.5f, 2f, 0f, 0f) != 1)
                throw new InvalidOperationException("Hit testing and handled state must be independent.");
        }
        finally
        {
            callback.SetValue(null, null);
        }
    }

    private static bool CheckText(uint window, uint type, uint source, uint destination,
        int first, int second, int third, float x, float y, float z, float w, ref bool result, string text)
    {
        if (window != 21 || source != 22 || destination != 23 || first != 1 || second != 2 || third != 3
            || x != 0f || y != 0f || z != 0f || w != 0f || !result)
            throw new InvalidOperationException("Incorrect text event arguments.");
        result = text == "" || text == "\u2603";
        return type == 5;
    }

    private static int SendText(uint type, string text)
    {
        IntPtr units = Marshal.StringToCoTaskMemUni(text + "tail");
        try { return (int)Invoke("DispatchText", 21u, type, 22u, 23u, 1, 2, 3, units, text.Length); }
        finally { Marshal.FreeCoTaskMem(units); }
    }

    private static void CheckTextDispatch()
    {
        const BindingFlags flags = BindingFlags.Static | BindingFlags.NonPublic;
        var callback = Bridge.GetField("processEvent", flags);
        callback.SetValue(null, typeof(UiEventBridgeTests).GetMethod("CheckText", flags));
        try
        {
            if (SendText(5, "\u2603") != 3 || SendText(6, "") != 2 || SendText(6, "a") != 0)
                throw new InvalidOperationException("A text event must carry its text and return the result.");
        }
        finally
        {
            callback.SetValue(null, null);
        }
    }

    private static void CheckRegistration()
    {
        uint closed = 0;
        int swaps = 0;
        IntPtr table = Marshal.AllocCoTaskMem(7 * IntPtr.Size);
        try
        {
            for (int i = 0; i < 7; ++i)
                Marshal.WriteIntPtr(table, i * IntPtr.Size, IntPtr.Zero);
            IntPtr proxy = Marshal.GetIUnknownForObject(new Action<uint>(value => closed = value));
            try
            {
                Marshal.WriteIntPtr(table, 3 * IntPtr.Size, proxy);
                if ((int)Invoke("InstallCallbacks", table) != 1)
                    throw new InvalidOperationException("Failed to register UI callbacks.");
            }
            finally { Marshal.Release(proxy); }
            if ((int)Invoke("Notify", 3, 42u, IntPtr.Zero, 0) != 1 || closed != 42)
                throw new InvalidOperationException("Missing window close callback.");
            proxy = Marshal.GetIUnknownForObject(new Action<uint>(value => { throw new NullReferenceException(); }));
            try
            {
                Marshal.WriteIntPtr(table, 3 * IntPtr.Size, proxy);
                if ((int)Invoke("InstallCallbacks", table) != 1)
                    throw new InvalidOperationException("Failed to register a faulting UI callback.");
            }
            finally { Marshal.Release(proxy); }
            if ((int)Invoke("Notify", 3, 43u, IntPtr.Zero, 0) != -2)
                throw new InvalidOperationException("A script fault must be distinct from a failed delivery.");
            Marshal.WriteIntPtr(table, 3 * IntPtr.Size, IntPtr.Zero);
            if ((int)Invoke("InstallCallbacks", table) != 1
                || (int)Invoke("Notify", 3, 73u, IntPtr.Zero, 0) != 0 || closed != 42)
                throw new InvalidOperationException("Closing a window called a stale callback.");

            proxy = Marshal.GetIUnknownForObject(new Action(() => ++swaps));
            try
            {
                if ((int)Invoke("RetainAction", 0u, proxy, 0UL) != 1)
                    throw new InvalidOperationException("Failed to retain the load screen action.");
            }
            finally { Marshal.Release(proxy); }
            if ((int)Invoke("Notify", 7, 0u, IntPtr.Zero, 0) != 1
                || (int)Invoke("Notify", 7, 0u, IntPtr.Zero, 0) != 0 || swaps != 1)
                throw new InvalidOperationException("Load screen callback must run exactly once.");
        }
        finally { Marshal.FreeCoTaskMem(table); }
    }

    public static int Main()
    {
        CheckDispatch();
        CheckTextDispatch();
        CheckRegistration();
        CheckGetter();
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
