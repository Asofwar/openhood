using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;
using Sims3.Gameplay.Core;
using Sims3.SimIFace;

public static class BootTraceTests
{
    public static int Main()
    {
        Assembly fixture = typeof(BootTraceTests).Assembly;
        var prepare = typeof(BootTrace).GetMethod("PrepareSavedLots", BindingFlags.Static | BindingFlags.NonPublic);
        var findAlarm = typeof(BootTrace).GetMethod("GetSavedGlobalAlarm", BindingFlags.Static | BindingFlags.NonPublic);
        const ulong group = 720;
        IntPtr rows = Marshal.AllocHGlobal(32);
        try
        {
            WriteRow(rows, 0, 11, 1, 0);
            WriteRow(rows, 16, 11, 0, 0);
            var args = new object[] { fixture, fixture, group, rows, 2 };
            Require(Rejects(prepare, args) && LotManager.Preloads == 0, "duplicate IDs fail before startup");

            WriteRow(rows, 16, 12, 0, 1);
            Require(Rejects(prepare, args) && LotManager.Preloads == 0, "reserved field must be zero");

            WriteRow(rows, 16, 12, 0, 0);
            World.GlobalObjectManagerId = new ObjectGuid(group + 1);
            Require(Rejects(prepare, args) && LotManager.Preloads == 0, "global group must match the native ID");

            World.GlobalObjectManagerId = new ObjectGuid(group);
            prepare.Invoke(null, args);
            Require(LotManager.Preloads == 1 && LotManager.GetLot(11).mIsEditable
                && !LotManager.GetLot(12).mIsEditable && !LotManager.GetLot(ulong.MaxValue).mIsEditable,
                "stock callback registration preserves lot identities and flags");

            var groupArgs = new object[] { fixture, fixture, group };
            LoadSaveManager.Group = new ObjectGroup(group + 1);
            Require(Rejects(findAlarm, groupArgs), "reject a mismatched restored group");
            LoadSaveManager.Group = new ObjectGroup(group);
            var alarm = findAlarm.Invoke(null, groupArgs);
            Require(ReferenceEquals(alarm, LoadSaveManager.Group.Data.mAlarmManager),
                "return the exact restored alarm object");
        }
        finally
        {
            Marshal.FreeHGlobal(rows);
        }
        return 0;
    }

    private static void WriteRow(IntPtr rows, int offset, long id, int editable, int reserved)
    {
        Marshal.WriteInt64(rows, offset, id);
        Marshal.WriteInt32(rows, offset + 8, editable);
        Marshal.WriteInt32(rows, offset + 12, reserved);
    }

    private static bool Rejects(MethodInfo method, object[] args)
    {
        try
        {
            method.Invoke(null, args);
            return false;
        }
        catch (TargetInvocationException error)
        {
            return error.InnerException is InvalidOperationException;
        }
    }

    private static void Require(bool success, string scenario)
    {
        if (!success)
            throw new InvalidOperationException("Synthetic saved lot check failed: " + scenario);
    }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        public readonly ulong mValue;

        public ObjectGuid(ulong value)
        {
            mValue = value;
        }
    }

    public static class World
    {
        public static ObjectGuid GlobalObjectManagerId { get; set; }
        internal static Action<ulong, bool> LotAdded;

        private static void OnLotAdded(ulong lotId, bool editable)
        {
            LotAdded(lotId, editable);
        }
    }

    public static class LoadSaveManager
    {
        public static ObjectGroup Group;

        public static ObjectGroup GetGlobalObjectGroup()
        {
            return Group;
        }
    }

    public sealed class ObjectGroup
    {
        public readonly ulong mId;
        public readonly Lot.SavedData Data = new Lot.SavedData();

        public ObjectGroup(ulong id)
        {
            mId = id;
        }

        public object FindAttachedObject(Type type)
        {
            return type == typeof(Lot.SavedData) ? Data : null;
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public class Lot
    {
        public readonly ulong mLotId;
        public readonly bool mIsEditable;

        public Lot(ulong id, bool editable)
        {
            mLotId = id;
            mIsEditable = editable;
        }

        public sealed class SavedData
        {
            public readonly object mAlarmManager = new object();
        }
    }

    public static class LotManager
    {
        private static readonly Dictionary<ulong, Lot> lots = new Dictionary<ulong, Lot>();
        public static int Preloads { get; private set; }

        public static void PreWorldLoad()
        {
            ++Preloads;
            lots.Add(ulong.MaxValue, new Lot(ulong.MaxValue, false));
            World.LotAdded = (id, editable) => lots.Add(id, new Lot(id, editable));
        }

        public static Lot GetLot(ulong id)
        {
            return lots[id];
        }
    }
}
