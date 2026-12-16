using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Exchanges slot names, object GUIDs, packed tiles, room IDs and binary resources in count-prefixed blocks.</summary>
    public sealed class SlotNamesMarshaler : ICustomMarshaler
    {
        private enum Element { Name, FootprintNames, RoomId, Placement, UInt64, SlotInput, ObjectInput, Bytes }
        private static readonly SlotNamesMarshaler input = new SlotNamesMarshaler(Element.SlotInput);
        private static readonly SlotNamesMarshaler objects = new SlotNamesMarshaler(Element.ObjectInput);
        private static readonly SlotNamesMarshaler instance = new SlotNamesMarshaler(Element.Name);
        private static readonly SlotNamesMarshaler roomIds = new SlotNamesMarshaler(Element.RoomId);
        private static readonly SlotNamesMarshaler footprintNames = new SlotNamesMarshaler(Element.FootprintNames);
        private static readonly SlotNamesMarshaler pairs = new SlotNamesMarshaler(Element.UInt64);
        private static readonly SlotNamesMarshaler placement = new SlotNamesMarshaler(Element.Placement);
        private static readonly SlotNamesMarshaler bytes = new SlotNamesMarshaler(Element.Bytes);
        private readonly Element element;

        private SlotNamesMarshaler(Element element)
        {
            this.element = element;
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            if (cookie == "simulation-keys" || cookie == "featured-items")
                return placement;
            if (cookie == "footprint-names")
                return footprintNames;
            if (cookie == "color-bytes" || cookie == "stream-result")
                return bytes;
            if (cookie == "object-ids")
                return objects;
            if (cookie == "slot-input" || cookie == "color-input")
                return input;
            if (cookie == "screen-coverage" || cookie == "resolution-list" || cookie == "slot-children" || cookie == "floor-tiles" || cookie == "route-owners")
                return pairs;
            return cookie == "room-ids" ? roomIds : instance;
        }

        /// <summary>Replace a managed result only when native code supplied an array.</summary>
        public static void AdoptIndices(ref int[] indices, IntPtr data)
        {
            if (data != IntPtr.Zero)
                indices = (int[])roomIds.MarshalNativeToManaged(data);
        }

        public static void AdoptPondIds(ref uint[] ids, IntPtr data)
        {
            if (data != IntPtr.Zero && !PondBridge.TakeIds(data, ref ids))
                throw new MarshalDirectiveException("Invalid pond ID block.");
        }

        public static void AdoptContentBytes(ref byte[] result, IntPtr data)
        {
            if (data != IntPtr.Zero)
                result = (byte[])bytes.MarshalNativeToManaged(data);
        }

        public static void AdoptCachedBytes(ref byte[] result, IntPtr data)
        {
            result = data == IntPtr.Zero ? null : (byte[])bytes.MarshalNativeToManaged(data);
        }

        public static void AdoptKeyTable(ref byte[] result, IntPtr data)
        {
            if (data == IntPtr.Zero)
                return;
            try
            {
                int words = Marshal.ReadInt32(data);
                if (words < 1 || words > 1 + 4 * ushort.MaxValue || (words - 1) % 4 != 0
                    || Marshal.ReadInt32(data, 4) != (words - 1) / 4)
                    throw new MarshalDirectiveException("Invalid modular key table.");
                byte[] bytes = new byte[words * 4];
                Marshal.Copy(IntPtr.Add(data, 4), bytes, 0, bytes.Length);
                result = bytes;
            }
            finally
            {
                Marshal.FreeCoTaskMem(data);
            }
        }

        public static void AdoptRoadValues(ref float[] values, IntPtr data)
        {
            if (data == IntPtr.Zero)
                return;
            try
            {
                int n = Marshal.ReadInt32(data);
                if (n < 0 || n > int.MaxValue / sizeof(float) - 1)
                    throw new MarshalDirectiveException("Invalid road array count.");
                var result = new float[n];
                if (n > 0)
                    Marshal.Copy(IntPtr.Add(data, sizeof(float)), result, 0, n);
                values = result;
            }
            finally
            {
                Marshal.FreeCoTaskMem(data);
            }
        }

        public static void AdoptPositions(ref float[] positions, IntPtr data)
        {
            if (data != IntPtr.Zero && !PuddleBridge.Take(data, ref positions))
                throw new MarshalDirectiveException("Invalid position block.");
        }

        public static void AdoptPlacementValues(ref ulong[] values, IntPtr data)
        {
            if (data != IntPtr.Zero)
                values = (ulong[])placement.MarshalNativeToManaged(data);
        }

        private bool IsInput
        {
            get { return element == Element.SlotInput || element == Element.ObjectInput; }
        }

        public object MarshalNativeToManaged(IntPtr buffer)
        {
            if (IsInput)
                throw new NotSupportedException("Array arguments are input only.");
            if (buffer == IntPtr.Zero)
                return null;
            try
            {
                int count = Marshal.ReadInt32(buffer);
                if (element == Element.Bytes)
                {
                    if (count < 0 || count > int.MaxValue - sizeof(int))
                        throw new MarshalDirectiveException("Invalid resource byte count.");
                    var data = new byte[count];
                    if (count != 0)
                        Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), data, 0, count);
                    return data;
                }
                if (element == Element.Placement && count == 0)
                    return new ulong[0];
                if (element == Element.FootprintNames && count == 0)
                    return new uint[0];
                if (count <= 0 || count > int.MaxValue / sizeof(uint) - 1)
                    throw new MarshalDirectiveException("Invalid native array count.");
                if (element == Element.UInt64 || element == Element.Placement)
                {
                    if ((count & 1) != 0)
                        throw new MarshalDirectiveException("Incomplete 64-bit result.");
                    var values = new ulong[count / 2];
                    for (int index = 0; index < values.Length; index++)
                        values[index] = unchecked((ulong)Marshal.ReadInt64(buffer, sizeof(uint) + index * sizeof(ulong)));
                    return values;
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
            if (!IsInput)
                throw new NotSupportedException("Result arrays cannot be passed as route arguments.");
            if (value == null)
                return IntPtr.Zero;
            if (element == Element.ObjectInput)
            {
                var ids = value as ulong[];
                if (ids == null)
                    throw new MarshalDirectiveException("Expected object identifiers.");
                IntPtr data = Marshal.AllocCoTaskMem(checked(sizeof(int) + ids.Length * sizeof(ulong)));
                Marshal.WriteInt32(data, ids.Length);
                for (int index = 0; index < ids.Length; ++index)
                    Marshal.WriteInt64(data, sizeof(int) + index * sizeof(ulong), unchecked((long)ids[index]));
                return data;
            }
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
            if (IsInput && buffer != IntPtr.Zero)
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
