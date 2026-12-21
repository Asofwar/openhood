using System;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using OpenHood.Compat;

public static class SacsEventBridgeTests
{
    private delegate void Callback(uint type, uint subtype, uint id, string message);
    private delegate void Acquisition(ulong task, object result, int kind, bool reset);

    private sealed class Queue
    {
        internal static int Finalized;
        internal readonly Callback Native;
        internal int Calls;

        internal Queue()
        {
            Native = OnEvent;
        }

        ~Queue()
        {
            Interlocked.Increment(ref Finalized);
        }

        private void OnEvent(uint family, uint subtype, uint id, string message)
        {
            if (family != 80 || subtype != 3 || id != 0x81234567u || message != string.Empty)
                throw new InvalidOperationException("Incorrect event arguments.");
            Calls++;
        }
    }

    private static int Call(Type type, string method, params object[] args)
    {
        var target = type.GetMethod(method, BindingFlags.Static | BindingFlags.NonPublic);
        if (target == null)
            throw new InvalidOperationException("Missing SACS bridge method " + method + ".");
        return (int)target.Invoke(null, args);
    }

    private static void Register(Type type, uint handle, Delegate callback)
    {
        IntPtr pointer = Marshal.GetIUnknownForObject(callback);
        try
        {
            if (Call(type, "RegisterQueue", handle, pointer) != 1)
                throw new InvalidOperationException("Failed to register a queue callback.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
    }

    private static int Send(Type type, uint handle)
    {
        return Call(type, "Dispatch", handle, 80u, 3u, 0x81234567u, IntPtr.Zero, 0);
    }

    private static void TestQueues(Type type)
    {
        const uint first = 0x22fffffe, second = 0x22ffffff;
        var queue = new Queue();
        Register(type, first, queue.Native);
        GC.Collect();
        GC.WaitForPendingFinalizers();
        if (Send(type, first) != 1 || queue.Calls != 1 || Send(type, second) != 1 || queue.Calls != 1)
            throw new InvalidOperationException("An event did not reach exactly its own queue.");
        if (Call(type, "RegisterQueue", first, IntPtr.Zero) != 1 || Send(type, first) != 1 || queue.Calls != 1)
            throw new InvalidOperationException("A released queue still received an event.");
        GC.KeepAlive(queue);

        // The script finds an abandoned state machine only through the
        // finalizer, which releases both the driver and the queue.
        int before = Queue.Finalized;
        const int count = 200;
        var maker = new Thread(delegate()
        {
            for (uint i = 0; i < count; i++)
                Register(type, 0x22100000u + i, new Queue().Native);
        });
        maker.Start();
        maker.Join();
        for (int i = 0; i < 3; i++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
        }
        if (Queue.Finalized - before < count * 9 / 10)
            throw new InvalidOperationException("The bridge keeps abandoned queues alive: "
                + (Queue.Finalized - before) + " of " + count + " were finalized.");
        for (uint i = 0; i < count; i++)
            if (Send(type, 0x22100000u + i) != 1)
                throw new InvalidOperationException("An event for a collected queue was reported as a failure.");
    }

    public static void Main()
    {
        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SacsEventBridge", true);
        TestQueues(type);
        int calls = 0;
        IntPtr pointer;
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
            if (calls != 3 || (int)acquired.Invoke(null, new object[] { IntPtr.Zero, current, expected }) != 0)
                throw new InvalidOperationException("Wrong acquisition callback count.");
        }
        finally
        {
            Marshal.Release(pointer);
        }
        Console.WriteLine("SACS event bridge tests passed.");
    }
}
