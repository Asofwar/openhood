using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

public static class SacsEventBridgeTests
{
    private delegate void Callback(uint type, uint subtype, uint id, string message);
    private delegate void Acquisition(ulong task, object result, int kind, bool reset);

    public static void Main()
    {
        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SacsEventBridge", true);
        var dispatch = type.GetMethod("Dispatch", BindingFlags.Static | BindingFlags.NonPublic);
        int calls = 0;
        Callback callback = delegate(uint family, uint subtype, uint id, string message)
        {
            if (family != 80 || subtype != 3 || id != 0x81234567u || message != string.Empty)
                throw new InvalidOperationException("Incorrect event arguments.");
            calls++;
        };
        IntPtr pointer = Marshal.GetIUnknownForObject(callback);
        try
        {
            var args = new object[] { pointer, 80u, 3u, 0x81234567u, IntPtr.Zero, 0 };
            if ((int)dispatch.Invoke(null, args) != 1 || calls != 1)
                throw new InvalidOperationException("Failed to deliver event to managed delegate.");
            args[0] = IntPtr.Zero;
            if ((int)dispatch.Invoke(null, args) != 0 || calls != 1)
                throw new InvalidOperationException("Accepted a null callback.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
        var acquired = type.GetMethod("DispatchAcquisition", BindingFlags.Static | BindingFlags.NonPublic);
        ulong current = 0xfedcba9876543210UL;
        uint expected = 0x20123456u;
        Acquisition receive = delegate(ulong task, object result, int kind, bool reset)
        {
            if (task != current || !(result is uint) || (uint)result != expected || kind != 3 || reset)
                throw new InvalidOperationException("Incorrect acquisition result.");
            calls++;
        };
        pointer = Marshal.GetIUnknownForObject(receive);
        try
        {
            foreach (uint result in new uint[] { expected, unchecked((uint)-7), unchecked((uint)-9) })
            {
                expected = result;
                if ((int)acquired.Invoke(null, new object[] { pointer, current, result }) != 1)
                    throw new InvalidOperationException("Failed to deliver the driver result.");
            }
            if (calls != 4 || (int)acquired.Invoke(null, new object[] { IntPtr.Zero, current, expected }) != 0)
                throw new InvalidOperationException("Wrong acquisition callback count.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
        Console.WriteLine("SACS event bridge tests passed.");
    }
}
