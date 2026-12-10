using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Copies a slot-name alias result into a managed unsigned array.</summary>
    public sealed class SlotNamesMarshaler : ICustomMarshaler
    {
        private static readonly SlotNamesMarshaler instance = new SlotNamesMarshaler();

        private SlotNamesMarshaler()
        {
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            if (buffer == IntPtr.Zero)
                return null;
            try
            {
                int count = Marshal.ReadInt32(buffer);
                if (count <= 0 || count > int.MaxValue / sizeof(uint) - 1)
                    throw new MarshalDirectiveException("Invalid slot name count.");
                var names = new uint[count];
                for (int index = 0; index < count; index++)
                    names[index] = unchecked((uint)Marshal.ReadInt32(buffer, (index + 1) * sizeof(uint)));
                return names;
            }
            finally
            {
                Marshal.FreeCoTaskMem(buffer);
            }
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            throw new NotSupportedException("Slot name marshaling supports native results only.");
        }

        public void CleanUpNativeData(IntPtr buffer)
        {
        }

        public void CleanUpManagedData(object value)
        {
        }

        public int GetNativeDataSize()
        {
            return IntPtr.Size;
        }
    }
}
