using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

// A save must succeed whatever one object does at that moment.
public static class SavedObjectRowsTests
{
    private const BindingFlags Hidden = BindingFlags.Instance | BindingFlags.Static | BindingFlags.NonPublic;
    private static readonly Type Rows = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedObjectRows", true);
    private static readonly List<string> Log = new List<string>();

    public static int Main()
    {
        VerifyObjects();
        VerifyGroups();
        VerifyLine();
        Console.WriteLine("Saved object rows check passed.");
        return 0;
    }

    private static int Save(ulong id)
    {
        if (id == 11)
            throw new InvalidOperationException("broken\r\nobject");
        return id == 10 ? -1 : (int)id;
    }

    private static int Stack(ulong id)
    {
        Require(id != 10 && id != 11, "an object without a record has no stack");
        if (id == 13)
            throw new NullReferenceException();
        return (int)id + 100;
    }

    private static void VerifyObjects()
    {
        Require(Write(new Func<ulong, int>(id => 1), new Func<ulong, int>(id => -1), 5, -2, 10, -1, 11, -1, 12, -1, 13, -1)
            == "1/-1 -1/-1 -1/-1 12/112 13/-1", "one object without a script or a stack does not end the save");
        Require(Log.Count == 3, "each of them has one line");
        Require(Log[0] == "SAVED_OBJECT_NOT_KEPT object 000000000000000A: it has no script", Log[0]);
        Require(Log[1].StartsWith("SAVED_OBJECT_NOT_KEPT object 000000000000000B: "
            + "System.InvalidOperationException: broken | object | ")
            && Log[1].Contains("SavedObjectRowsTests.Save"), "the line has the type, the message and the stack: " + Log[1]);
        Require(Log[2].StartsWith("SAVED_STACK_FAILED object 000000000000000D: System.NullReferenceException"), Log[2]);
    }

    private static void VerifyGroups()
    {
        Func<ulong, int> throwing = id => { throw new InvalidOperationException("handler"); };
        Require(Write(throwing, new Func<ulong, int>(id => 7), 5, -2, 12, -1) == "7/-1 12/112",
            "a group whose handler threw gets its record");
        Require(Log.Count == 1 && Log[0].StartsWith("SAVED_GROUP_HANDLER_FAILED group 0000000000000005: "
            + "System.InvalidOperationException: handler"), "and a line");
        try
        {
            Write(new Func<ulong, int>(id => -1), new Func<ulong, int>(id => 7), 5, -2);
        }
        catch (TargetInvocationException error)
        {
            Require(error.InnerException.Message.Contains("0000000000000005"), "the unknown group is named");
            return;
        }
        throw new InvalidOperationException("The objects of an unknown group cannot be loaded.");
    }

    private static void VerifyLine()
    {
        var inner = new InvalidOperationException("inside");
        var line = (string)Rows.GetMethod("OneLine", Hidden).Invoke(null,
            new object[] { new TargetInvocationException(inner) });
        Require(line == "System.InvalidOperationException: inside", "a reflected call shows its cause: " + line);
    }

    // The numbers are pairs of a GUID and the record field of its row.
    private static string Write(Func<ulong, int> group, Func<ulong, int> addGroup, params long[] pairs)
    {
        Log.Clear();
        var rows = Activator.CreateInstance(Rows, Hidden, null, new object[] { group, new Func<ulong, int>(Save),
            new Func<ulong, int>(Stack), addGroup, new Action<string>(Log.Add) }, null);
        int count = pairs.Length / 2;
        IntPtr links = Marshal.AllocHGlobal(16 * count);
        try
        {
            for (int index = 0; index < count; ++index)
            {
                Marshal.WriteInt64(links, 16 * index, pairs[2 * index]);
                Marshal.WriteInt32(links, 16 * index + 8, (int)pairs[2 * index + 1]);
                Marshal.WriteInt32(links, 16 * index + 12, -1);
            }
            Rows.GetMethod("Write", Hidden).Invoke(rows, new object[] { links, count });
            var written = new string[count];
            for (int index = 0; index < count; ++index)
                written[index] = Marshal.ReadInt32(links, 16 * index + 8) + "/" + Marshal.ReadInt32(links, 16 * index + 12);
            return string.Join(" ", written);
        }
        finally { Marshal.FreeHGlobal(links); }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
