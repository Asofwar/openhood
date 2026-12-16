using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Copies and releases the recorder's eight signed words.</summary>
    public sealed class VideoSettingsMarshaler : ICustomMarshaler
    {
        private static readonly VideoSettingsMarshaler instance = new VideoSettingsMarshaler();

        private VideoSettingsMarshaler()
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
                if (Marshal.ReadInt32(buffer) != 8)
                    throw new MarshalDirectiveException("Invalid video settings count.");
                var settings = new int[8];
                Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), settings, 0, settings.Length);
                return settings;
            }
            finally
            {
                Marshal.FreeCoTaskMem(buffer);
            }
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            throw new NotSupportedException("Video settings marshaling supports native results only.");
        }

        public void CleanUpNativeData(IntPtr token)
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
