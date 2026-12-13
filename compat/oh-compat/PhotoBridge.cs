using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Counted photo subjects and a boxed result for the original waiting task.</summary>
    public sealed class PhotoBridge : ICustomMarshaler
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ResultSink(IntPtr callback, ulong task, ulong instance, uint type, uint group);
        private static readonly ResultSink sink = Dispatch;
        private static readonly PhotoBridge subjects = new PhotoBridge();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_enable_photo_results_v1", ExactSpelling = true)]
        private static extern int Register(IntPtr result);

        internal static void Enable()
        {
            if (Register(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Cannot register the photo result callback.");
        }

        private static int Dispatch(IntPtr callback, ulong task, ulong instance, uint type, uint group)
        {
            try
            {
                Type resource = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.ResourceKey", true);
                return Deliver(resource, callback, task, instance, type, group);
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Cannot deliver photo result. " + error);
                return 0;
            }
        }

        private static int Deliver(Type resource, IntPtr callback, ulong task, ulong instance, uint type, uint group)
        {
            if (callback == IntPtr.Zero)
                return 0;
            var receiver = (Delegate)Marshal.GetObjectForIUnknown(callback);
            var key = Activator.CreateInstance(resource, instance, type, group);
            const int resourceKey = 135;
            receiver.DynamicInvoke(task, key, resourceKey, false);
            return 1;
        }

        private PhotoBridge() { }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return subjects;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            var array = value as Array;
            Type element = array == null ? null : value.GetType().GetElementType();
            if (element == null || array.Rank != 1 || array.GetLowerBound(0) != 0
                || element.FullName != "Sims3.SimIFace.ObjectGuid")
                throw new MarshalDirectiveException("Expected a photo subject array.");
            var guid = element.GetProperty("Value");
            if (guid == null || guid.PropertyType != typeof(ulong) || !guid.CanRead)
                throw new MarshalDirectiveException("Unexpected photo subject ID.");
            IntPtr data = Marshal.AllocCoTaskMem(checked(sizeof(int) + array.Length * sizeof(ulong)));
            try
            {
                Marshal.WriteInt32(data, array.Length);
                for (int i = 0; i < array.Length; ++i)
                {
                    ulong id = (ulong)guid.GetValue(array.GetValue(i), null);
                    Marshal.WriteInt64(data, sizeof(int) + i * sizeof(ulong), unchecked((long)id));
                }
                return data;
            }
            catch
            {
                Marshal.FreeCoTaskMem(data);
                throw;
            }
        }

        public object MarshalNativeToManaged(IntPtr value)
        {
            throw new NotSupportedException("Photo subjects are input only.");
        }

        public void CleanUpNativeData(IntPtr data)
        {
            if (data != IntPtr.Zero)
                Marshal.FreeCoTaskMem(data);
        }

        public void CleanUpManagedData(object value) { }

        public int GetNativeDataSize()
        {
            return IntPtr.Size;
        }
    }
}