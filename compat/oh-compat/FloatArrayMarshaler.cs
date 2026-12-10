using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Passes a managed float array as a count-prefixed native buffer.</summary>
    public sealed class FloatArrayMarshaler : ICustomMarshaler
    {
        private static readonly FloatArrayMarshaler instance = new FloatArrayMarshaler();

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            var values = value as float[];
            if (values == null)
                throw new MarshalDirectiveException("Expected a float array.");
            IntPtr buffer = Marshal.AllocCoTaskMem(sizeof(int) + values.Length * sizeof(float));
            Marshal.WriteInt32(buffer, values.Length);
            if (values.Length != 0)
                Marshal.Copy(values, 0, IntPtr.Add(buffer, sizeof(int)), values.Length);
            return buffer;
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            throw new NotSupportedException("Float array marshaling supports arguments only.");
        }

        public void CleanUpNativeData(IntPtr buffer)
        {
            if (buffer != IntPtr.Zero)
                Marshal.FreeCoTaskMem(buffer);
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
