using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Passes a managed float array as a count-prefixed native buffer,
    /// and copies such a buffer returned by the engine, which it then frees.</summary>
    public sealed class FloatArrayMarshaler : ICustomMarshaler
    {
        private static readonly FloatArrayMarshaler instance = new FloatArrayMarshaler(false);
        private static readonly FloatArrayMarshaler results = new FloatArrayMarshaler(true);
        private readonly bool result;

        private FloatArrayMarshaler(bool result)
        {
            this.result = result;
        }

        /// <summary>The cookie "result" selects the marshaler for engine results.</summary>
        public static ICustomMarshaler GetInstance(string cookie)
        {
            return cookie == "result" ? results : instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (result)
                throw new NotSupportedException("Float array results are not passed to the engine.");
            if (value == null)
                return IntPtr.Zero;
            var values = value as float[];
            if (values == null)
                throw new MarshalDirectiveException("Expected a float array.");
            IntPtr buffer = Marshal.AllocCoTaskMem(checked(sizeof(int) + values.Length * sizeof(float)));
            Marshal.WriteInt32(buffer, values.Length);
            if (values.Length != 0)
                Marshal.Copy(values, 0, IntPtr.Add(buffer, sizeof(int)), values.Length);
            return buffer;
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            if (!result)
                throw new NotSupportedException("Float array arguments are not copied back.");
            if (buffer == IntPtr.Zero)
                return null;
            try
            {
                int count = Marshal.ReadInt32(buffer);
                if (count < 0 || count > int.MaxValue / sizeof(float) - 1)
                    throw new MarshalDirectiveException("Invalid native float array count.");
                var values = new float[count];
                if (count != 0)
                    Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), values, 0, count);
                return values;
            }
            finally
            {
                Marshal.FreeCoTaskMem(buffer);
            }
        }

        public void CleanUpNativeData(IntPtr buffer)
        {
            // An engine result is freed once it is copied.
            if (!result && buffer != IntPtr.Zero)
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
