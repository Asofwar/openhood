using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Passes the signed room list and its length to the route service.</summary>
    public sealed class RouteRoomMarshaler : ICustomMarshaler
    {
        private static readonly RouteRoomMarshaler instance = new RouteRoomMarshaler();

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            var rooms = value as int[];
            if (rooms == null)
                throw new MarshalDirectiveException("Expected a signed room list.");
            IntPtr buffer = Marshal.AllocCoTaskMem(checked((rooms.Length + 1) * sizeof(int)));
            Marshal.WriteInt32(buffer, rooms.Length);
            if (rooms.Length != 0)
                Marshal.Copy(rooms, 0, IntPtr.Add(buffer, sizeof(int)), rooms.Length);
            return buffer;
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            throw new NotSupportedException("Room lists are input parameters.");
        }

        public void CleanUpNativeData(IntPtr buffer)
        {
            if (buffer != IntPtr.Zero)
                Marshal.FreeCoTaskMem(buffer);
        }

        public void CleanUpManagedData(object value) { }

        public int GetNativeDataSize() { return IntPtr.Size; }
    }
}
