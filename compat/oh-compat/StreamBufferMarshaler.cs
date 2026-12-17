using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>
    /// A pinned managed buffer borrowed by one StreamHost import. The caller
    /// sees writes in its original array, including a partial read at EOF.
    /// </summary>
    public sealed class StreamBufferMarshaler : ICustomMarshaler
    {
        private static readonly StreamBufferMarshaler bytes = new StreamBufferMarshaler(false);
        private static readonly StreamBufferMarshaler chars = new StreamBufferMarshaler(true);
        private readonly bool wide;

        private StreamBufferMarshaler(bool wide)
        {
            this.wide = wide;
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            if (cookie == "bytes")
                return bytes;
            if (cookie == "chars")
                return chars;
            throw new MarshalDirectiveException("Unknown stream element type.");
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            if (wide ? !(value is char[]) : !(value is byte[]))
                throw new MarshalDirectiveException("Unexpected stream buffer type.");
            var array = (Array)value;
            var pin = GCHandle.Alloc(array, GCHandleType.Pinned);
            var block = IntPtr.Zero;
            try
            {
                block = Marshal.AllocCoTaskMem(3 * IntPtr.Size);
                Marshal.WriteIntPtr(block, pin.AddrOfPinnedObject());
                Marshal.WriteIntPtr(block, IntPtr.Size, new IntPtr(array.Length));
                Marshal.WriteIntPtr(block, 2 * IntPtr.Size, GCHandle.ToIntPtr(pin));
                return block;
            }
            catch
            {
                if (block != IntPtr.Zero)
                    Marshal.FreeCoTaskMem(block);
                pin.Free();
                throw;
            }
        }

        public void CleanUpNativeData(IntPtr block)
        {
            if (block == IntPtr.Zero)
                return;
            var pin = GCHandle.FromIntPtr(Marshal.ReadIntPtr(block, 2 * IntPtr.Size));
            pin.Free();
            Marshal.FreeCoTaskMem(block);
        }

        public object MarshalNativeToManaged(IntPtr block)
        {
            throw new NotSupportedException("Stream buffers are passed by reference to their storage.");
        }

        public int GetNativeDataSize() { return IntPtr.Size; }
        public void CleanUpManagedData(object value) { }
    }
}
