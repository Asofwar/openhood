using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Converts the offline recorder result token to a fresh settings array.</summary>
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

        public object MarshalNativeToManaged(IntPtr token)
        {
            if (token != new IntPtr(1))
                throw new MarshalDirectiveException("Unexpected offline video settings token.");

            // Low, small, AVI, main scene only, seconds, audio, virtual timing, and database recording.
            return new[] { 0, 0, 0, 0, 60, 0, 0, 0 };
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
