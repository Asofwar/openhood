using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Copies and releases the recorder's eight signed words.</summary>
    public sealed class VideoSettingsMarshaler : ICustomMarshaler
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int StatusSink();
        private static readonly StatusSink sink = DispatchStatus;
        private static MethodInfo statusChanged;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_set_recording_status_sink_v1", ExactSpelling = true)]
        private static extern int Register(IntPtr callback);

        internal static void EnableNotifications(Assembly scriptCore)
        {
            statusChanged = scriptCore.GetType("ScriptCore.VideoRecorder", true).GetMethod(
                "StatusChanged", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static,
                null, Type.EmptyTypes, null);
            if (statusChanged == null || statusChanged.ReturnType != typeof(void)
                || Register(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Cannot register recording state notifications.");
        }

        private static int DispatchStatus()
        {
            try
            {
                statusChanged.Invoke(null, null);
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Cannot deliver video state change. " + error.GetBaseException());
                return 0;
            }
        }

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
