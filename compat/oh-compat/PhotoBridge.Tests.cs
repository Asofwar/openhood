using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        public ulong Value { get; set; }
    }

    public struct ResourceKey
    {
        public readonly ulong Instance;
        public readonly uint Type;
        public readonly uint Group;
        public ResourceKey(ulong instance, uint type, uint group)
        {
            Instance = instance;
            Type = type;
            Group = group;
        }
    }
}

internal static class PhotoBridgeTests
{
    private delegate void Result(ulong task, object value, int kind, bool reset);

    public static void Main()
    {
        var bridge = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.PhotoBridge", true);
        var input = (ICustomMarshaler)bridge.GetMethod("GetInstance").Invoke(null, new object[] { "" });
        if (input.MarshalManagedToNative(null) != IntPtr.Zero)
            throw new Exception("Null subjects");
        var guid = new Sims3.SimIFace.ObjectGuid { Value = 0xfedcba9876543210 };
        foreach (var list in new[] { new Sims3.SimIFace.ObjectGuid[0],
            new[] { guid, new Sims3.SimIFace.ObjectGuid(), guid } })
        {
            IntPtr p = input.MarshalManagedToNative(list);
            try
            {
                GC.Collect();
                if (p == IntPtr.Zero || Marshal.ReadInt32(p) != list.Length)
                    throw new Exception("Subject count");
                for (int i = 0; i < list.Length; i++)
                    if (unchecked((ulong)Marshal.ReadInt64(p, 4 + 8 * i)) != list[i].Value)
                        throw new Exception("Subject order or truncated ID");
            }
            finally
            {
                input.CleanUpNativeData(p);
            }
        }
        try
        {
            input.MarshalManagedToNative(new ulong[2]);
            throw new Exception("Unexpected argument accepted");
        }
        catch (MarshalDirectiveException) { }

        int calls = 0;
        Result receiver = delegate(ulong task, object value, int kind, bool reset)
        {
            var key = (Sims3.SimIFace.ResourceKey)value;
            if (task != 0xfedcba9876543210 || key.Instance != 0xa5f1234534567890
                || key.Type != 17 || key.Group != 0x87654321 || reset || kind != 135)
                throw new Exception("Photo callback payload");
            calls++;
        };
        var dispatch = bridge.GetMethod("Deliver", BindingFlags.Static | BindingFlags.NonPublic);
        var pointer = Marshal.GetIUnknownForObject(receiver);
        try
        {
            GC.Collect();
            object[] args = {typeof(Sims3.SimIFace.ResourceKey), pointer, guid.Value,
                0xa5f1234534567890UL, 17u, 0x87654321u};
            if ((int)dispatch.Invoke(null, args) != 1 || calls != 1)
                throw new Exception("Notification lost");
            args[1] = IntPtr.Zero;
            if ((int)dispatch.Invoke(null, args) != 0 || calls != 1)
                throw new Exception("Null receiver");
        }
        finally
        {
            Marshal.Release(pointer);
        }
    }
}