using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // Gives every object of a save its place in the graph of the scripts. Like the
    // original, it goes on when one object has no script or its script throws: the
    // row of that object then names no record, and the next load makes a new script
    // of its class.
    internal sealed class SavedObjectRows
    {
        private const int Size = 16;
        private const int GroupRow = -2;

        private readonly Func<ulong, int> group;
        private readonly Func<ulong, int> save;
        private readonly Func<ulong, int> stack;
        private readonly Func<ulong, int> addGroup;
        private readonly Action<string> log;

        // `addGroup` gives a group its record after `group` threw.
        internal SavedObjectRows(Func<ulong, int> group, Func<ulong, int> save, Func<ulong, int> stack,
            Func<ulong, int> addGroup, Action<string> log)
        {
            this.group = group;
            this.save = save;
            this.stack = stack;
            this.addGroup = addGroup;
            this.log = log;
        }

        // A row is a GUID and two signed 32-bit numbers, the record and the task stack.
        internal void Write(IntPtr links, int count)
        {
            for (int index = 0; index < count; ++index)
            {
                IntPtr row = IntPtr.Add(links, Size * index);
                ulong id = unchecked((ulong)Marshal.ReadInt64(row));
                int task = -1;
                int record = Marshal.ReadInt32(row, 8) == GroupRow ? Group(id) : Object(id, out task);
                Marshal.WriteInt32(row, 8, record);
                Marshal.WriteInt32(row, 12, task);
            }
        }

        private int Group(ulong id)
        {
            int record;
            try { record = group(id); }
            catch (Exception error)
            {
                log("SAVED_GROUP_HANDLER_FAILED group " + id.ToString("X16") + ": " + OneLine(error));
                record = addGroup(id);
            }
            if (record < 0)
                throw new InvalidOperationException("The scripts have no object group " + id.ToString("X16") + ".");
            return record;
        }

        private int Object(ulong id, out int task)
        {
            task = -1;
            int record;
            try { record = save(id); }
            catch (Exception error)
            {
                log("SAVED_OBJECT_NOT_KEPT object " + id.ToString("X16") + ": " + OneLine(error));
                return -1;
            }
            if (record < 0)
            {
                log("SAVED_OBJECT_NOT_KEPT object " + id.ToString("X16") + ": it has no script");
                return -1;
            }
            try { task = stack(id); }
            catch (Exception error)
            {
                log("SAVED_STACK_FAILED object " + id.ToString("X16") + ": " + OneLine(error));
            }
            return record;
        }

        // One event is one line of the stage log, with the stack that names the cause.
        internal static string OneLine(Exception error)
        {
            var call = error as TargetInvocationException;
            return (call == null || call.InnerException == null ? error : call.InnerException).ToString()
                .Replace("\r", "").Replace("\n", " | ");
        }
    }
}
