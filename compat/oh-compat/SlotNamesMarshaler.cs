using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Exchanges slot names and reads child GUIDs or room IDs in count-prefixed blocks.</summary>
    public sealed class SlotNamesMarshaler : ICustomMarshaler
    {
        private enum Element { Name, RoomId, Child, Input }
        private static readonly SlotNamesMarshaler input = new SlotNamesMarshaler(Element.Input);
        private static readonly SlotNamesMarshaler instance = new SlotNamesMarshaler(Element.Name);
        private static readonly SlotNamesMarshaler roomIds = new SlotNamesMarshaler(Element.RoomId);
        private static readonly SlotNamesMarshaler children = new SlotNamesMarshaler(Element.Child);
        private readonly Element element;

        private SlotNamesMarshaler(Element element)
        {
            this.element = element;
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            if (cookie == "slot-input")
                return input;
            if (cookie == "slot-children")
                return children;
            return cookie == "room-ids" ? roomIds : instance;
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            if (element == Element.Input)
                throw new NotSupportedException("Routing slot arguments are input only.");
            if (buffer == IntPtr.Zero)
                return null;
            try
            {
                int count = Marshal.ReadInt32(buffer);
                if (count <= 0 || count > int.MaxValue / sizeof(uint) - 1)
                    throw new MarshalDirectiveException("Invalid native array count.");
                if (element == Element.Child)
                {
                    if ((count & 1) != 0)
                        throw new MarshalDirectiveException("Incomplete slot child GUID.");
                    var guids = new ulong[count / 2];
                    for (int index = 0; index < guids.Length; index++)
                        guids[index] = unchecked((ulong)Marshal.ReadInt64(buffer, sizeof(uint) + index * sizeof(ulong)));
                    return guids;
                }
                if (element == Element.RoomId)
                {
                    var rooms = new int[count];
                    Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), rooms, 0, count);
                    return rooms;
                }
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
            if (element != Element.Input)
                throw new NotSupportedException("Result arrays cannot be passed as slot arguments.");
            if (value == null)
                return IntPtr.Zero;
            var names = value as uint[];
            if (names == null)
                throw new MarshalDirectiveException("Expected routing slot hashes.");
            IntPtr buffer = Marshal.AllocCoTaskMem(checked((names.Length + 1) * sizeof(uint)));
            Marshal.WriteInt32(buffer, names.Length);
            for (int index = 0; index < names.Length; ++index)
                Marshal.WriteInt32(buffer, (index + 1) * sizeof(uint), unchecked((int)names[index]));
            return buffer;
        }

        public void CleanUpNativeData(IntPtr buffer)
        {
            if (element == Element.Input && buffer != IntPtr.Zero)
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
