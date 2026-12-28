using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;
using Sims3.Gameplay.Core;
using Sims3.Gameplay.Actors;
using Sims3.Gameplay.CAS;
using Sims3.SimIFace;

public static class BootTraceTests
{
    // The native side raises both events by number; the scripts registered the
    // handlers of ScriptCore.World by name.
    private static void CheckObjectEvents()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        Type bridge = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.WorldEventBridge", true);
        MethodInfo register = bridge.GetMethod("Register", statics), raise = bridge.GetMethod("DispatchObjectEvent", statics);
        Require(raise != null, "the native side can raise object events");
        var log = new System.Collections.Generic.List<string>();
        World.ObjectEvent = log.Add;
        IntPtr type = Marshal.StringToHGlobalUni("Sims3.SimIFace.World, " + typeof(World).Assembly.GetName().Name);
        IntPtr update = Marshal.StringToHGlobalUni("OnObjectLotUpdate");
        IntPtr destruction = Marshal.StringToHGlobalUni("OnObjectPendingDestruction");
        try
        {
            raise.Invoke(null, new object[] { 17u, 5ul, 11ul, 2, 3 });
            Require(log.Count == 0, "an event without a handler is dropped");
            register.Invoke(null, new object[] { 0u, 17u, type, update });
            register.Invoke(null, new object[] { 0u, 19u, type, destruction });
            raise.Invoke(null, new object[] { 17u, 5ul, 11ul, 2, -1 });
            raise.Invoke(null, new object[] { 19u, 5ul, 0ul, 0, 0 });

            PropertyInfo failures = bridge.GetProperty("ObjectEventFailures", statics);
            Require(failures != null && (int)failures.GetValue(null, null) == 0, "no object event failed yet");
            var output = new System.IO.StringWriter();
            var error = Console.Error;
            World.ObjectEvent = delegate { throw new InvalidOperationException("handler"); };
            Console.SetError(output);
            try { raise.Invoke(null, new object[] { 17u, 5ul, 11ul, 2, -1 }); }
            finally { Console.SetError(error); }
            Require((int)failures.GetValue(null, null) == 1 && output.ToString().StartsWith(
                "OBJECT_EVENT_FAILED event=17 object=0000000000000005 lot=000000000000000B count=1 exception=System.InvalidOperationException: handler"),
                "a failed object event is counted and named");

            // Like an object's own script: both events and an effect's end count.
            register.Invoke(null, new object[] { 3u, 0u, type, destruction });
            output = new System.IO.StringWriter();
            Console.SetError(output);
            try
            {
                raise.Invoke(null, new object[] { 17u, 5ul, 11ul, 2, -1 });
                raise.Invoke(null, new object[] { 17u, 5ul, 11ul, 2, -1 });
                raise.Invoke(null, new object[] { 19u, 5ul, 0ul, 0, 0 });
                bridge.GetMethod("DeliverEffectFinished", statics).Invoke(null, new object[] { 9ul });
            }
            finally { Console.SetError(error); }
            string report = System.Text.Encoding.UTF8.GetString(BootTrace.ScriptFailureReport());
            Require(report.Contains("; callback object event 17 System.InvalidOperationException 3")
                && report.Contains("; callback object event 19 System.InvalidOperationException 1")
                && report.Contains("; callback effect finished "), "events are script failures: " + report);
            Require(output.ToString().Split(new[] { "OBJECT_EVENT_FAILED" }, StringSplitOptions.None).Length == 3,
                "only counts 2 and 4 are printed: " + output);
        }
        finally
        {
            foreach (IntPtr text in new[] { type, update, destruction }) Marshal.FreeHGlobal(text);
        }
        Require(string.Join(";", log) == "lot 5 11 2 -1;destroy 5 0", "object events keep their arguments");
    }

    public static int Main()
    {
        CheckStartupProgress();
        CheckObjectEvents();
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
            LotManager.PreWorldLoad();
            prepare.Invoke(null, args);
            Require(LotManager.Preloads == 1 && LotManager.GetLot(11).mIsEditable
                && !LotManager.GetLot(12).mIsEditable && !LotManager.GetLot(ulong.MaxValue).mIsEditable,
                "stock callback registration preserves lot identities and flags");

            var types = typeof(BootTrace).GetMethod("NotifySavedLotTypes", BindingFlags.Static | BindingFlags.NonPublic);
            Require(types != null, "the scripts hear the type of a saved lot");
            types.Invoke(null, new object[] { fixture, rows, 2 });
            Require(LotManager.GetLot(11).mLotType == LotType.Commercial
                && LotManager.GetLot(12).mLotType == LotType.Residential,
                "a lot takes the type of its saved description");
            Require(World.LotLoadEvents == "11=1 11 levels 11 bounds 12=0 12 levels 12 bounds ",
                "every saved lot hears its type, its levels, then its bounds, and the world lot does not");

            // The original records what a script's handler throws and loads on.
            World.LotLoadEvents = "";
            World.ThrowOnLotAdded = 11;
            World.ThrowOnLotType = 12;
            LotManager.PreWorldLoad();
            prepare.Invoke(null, args);
            Require(LotManager.GetLot(11) == null && LotManager.GetLot(12) != null,
                "a throwing handler of one lot leaves the next lot its event");
            types.Invoke(null, new object[] { fixture, rows, 2 });
            World.ThrowOnLotAdded = World.ThrowOnLotType = 0;
            Require(World.LotLoadEvents == "11 levels 11 bounds 12 levels 12 bounds ", "the load goes on: " + World.LotLoadEvents);
            string failures = System.Text.Encoding.UTF8.GetString(BootTrace.ScriptFailureReport());
            Require(failures.Contains("callback lot event 13 System.InvalidOperationException 1")
                && failures.Contains("callback lot event 16 "), "failed lot events are named: " + failures);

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
        VerifySavedSelection(fixture);
        VerifySavedInitializationOrder();
        VerifySavedPendingAdds();
        VerifySavedPendingDeletion();
        VerifySavedWorldLifetime();
        VerifyWorldReadyBarrier();
        VerifySavedWorldActivation();
        VerifySavedWorldNotifications();
        VerifyQuitNotification();
        VerifyFailedWorldNotification();
        VerifySavedStackAttachment();
        VerifySavedQuery();
        VerifyCreatedProxyRegistration();
        VerifyCreatedScriptLogic();
        VerifyCreationReports();
        VerifyCatalogTaskPublication();
        VerifyNewGameScriptOrder();
        VerifyNewGameGroups();
        VerifyNewGameScripts();
        VerifyNewGameConfirmation();
        VerifyFirstLot();
        VerifySavedSpatialTargets(fixture);
        VerifyEventQueueFactory(fixture);
        VerifyRandomGenerator(fixture);
        VerifyMissingServices(fixture);
        VerifyPrivateHostConstructor(fixture);
        return 0;
    }

    // SimIFace answers every roll with zero until the host publishes a generator.
    private static void VerifyRandomGenerator(Assembly fixture)
    {
        var publish = typeof(BootTrace).GetMethod("PublishRandomGenerator", BindingFlags.Static | BindingFlags.NonPublic);
        Require(publish != null, "startup publishes the script random generator");
        Require(AppDomain.CurrentDomain.GetData("RandomGen") == null, "the generator is absent before startup");
        publish.Invoke(null, new object[] { fixture });
        Require(AppDomain.CurrentDomain.GetData("RandomGen") is ScriptCore.Random,
            "managed rolls reach the host generator");
    }

    // A script reads its host service once and keeps null for the whole session,
    // so startup names every key that has a reader and no publisher.
    private static void VerifyMissingServices(Assembly fixture)
    {
        Require(string.Join(",", ScriptServices.KeysRead(typeof(ServiceReaders)).ToArray())
            == "ConsoleHost,Queries,RandomGen,TestService", "keys come from the reading code, each once");
        Require(ScriptServices.KeysRead(typeof(EventQueueUser)).Count == 0, "other calls are not readers");

        var output = new System.IO.StringWriter();
        Require(ScriptServices.Report(fixture, false, output) > 0, "a missing service is counted");
        var lines = output.ToString().Replace("\r", "").Split('\n');
        Require(Array.IndexOf(lines, "SCRIPT_SERVICE_MISSING\tTestService") >= 0, "the missing service is named");
        Require(!output.ToString().Contains("ConsoleHost") && !output.ToString().Contains("RandomGen")
            && !output.ToString().Contains("Queries"), "published and accepted keys are not reported");

        output = new System.IO.StringWriter();
        ScriptServices.Report(fixture, true, output);
        Require(output.ToString().Contains("SCRIPT_SERVICE_MISSING\tQueries"),
            "a loaded save needs the services that a bare startup leaves out");

        AppDomain.CurrentDomain.SetData("TestService", new object());
        output = new System.IO.StringWriter();
        ScriptServices.Report(fixture, false, output);
        Require(!output.ToString().Contains("TestService"), "a published service is not reported");
        Require(Rejects(typeof(ScriptServices).GetMethod("Report"),
            new object[] { typeof(Mono.Cecil.ModuleDefinition).Assembly, false, output }), "an assembly without readers is an error");
    }

    private static void VerifyPrivateHostConstructor(Assembly fixture)
    {
        var construct = typeof(BootTrace).GetMethod("Construct", BindingFlags.Static | BindingFlags.NonPublic);
        construct.Invoke(null, new object[] { fixture, "ScriptCore.ProfilerUtils" });
        Require(AppDomain.CurrentDomain.GetData("ProfilerUtils") is ScriptCore.ProfilerUtils,
            "a service with a private constructor is published");
    }

    private static class ServiceReaders
    {
        private static readonly object service = AppDomain.CurrentDomain.GetData("TestService");
        private static readonly object console = AppDomain.CurrentDomain.GetData("ConsoleHost");

        private static object Again() { return AppDomain.CurrentDomain.GetData("TestService") ?? service ?? console; }
        private static object Roll() { return AppDomain.CurrentDomain.GetData("RandomGen"); }
        private static class Nested
        {
            internal static object Find() { return AppDomain.CurrentDomain.GetData("Queries"); }
        }
    }

    private static class EventQueueUser
    {
        private static string Name() { return string.Concat("TestService", Environment.NewLine); }
    }

    // State machine clients acquired at run time take their event queue from
    // the constructor that the host-created EventQueueInitializer publishes.
    private static void VerifyEventQueueFactory(Assembly fixture)
    {
        var publish = typeof(BootTrace).GetMethod("PublishEventQueueFactory", BindingFlags.Static | BindingFlags.NonPublic);
        Require(publish != null, "startup publishes the event queue factory");
        Require(AppDomain.CurrentDomain.GetData("EventQueueCtor") == null, "the factory is absent before startup");
        publish.Invoke(null, new object[] { fixture });
        var factory = AppDomain.CurrentDomain.GetData("EventQueueCtor") as ConstructorInfo;
        Require(factory != null && factory.DeclaringType == typeof(ScriptCore.EventQueue)
            && factory.Invoke(new object[0]) is ScriptCore.EventQueue,
            "a run-time client can create its event queue");
    }

    private static void VerifySavedWorldNotifications()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        var verify = typeof(BootTrace).GetMethod("VerifySavedWorldNotifications", statics);
        Require(verify != null, "the saved world completion notification contract is available");
        verify.Invoke(null, new object[] { typeof(World) });
        Require(World.CompletionNotifications == 0, "checking event handlers does not send either notification");
        Require(Rejects(verify, new object[] { typeof(InvalidSaveNotification) }),
            "event 10 requires an unsigned 32-bit payload");
        Require(Rejects(verify, new object[] { typeof(InvalidWorldNotification) }),
            "event 7 requires a void handler");

        // The original records what a script's handler throws and loads on.
        World.ThrowOnWorldLoad = true;
        foreach (uint id in new uint[] { 5, 10, 9, 7 })
        {
            var deliver = typeof(BootTrace).GetMethod("NotifySavedWorld", statics);
            var arguments = id == 10 ? new object[] { 3u } : new object[0];
            deliver.Invoke(null, new object[] { typeof(World), id, arguments });
            string failures = System.Text.Encoding.UTF8.GetString(BootTrace.ScriptFailureReport());
            Require(failures.Contains("callback world event " + id + " System.InvalidOperationException 1"),
                "a throwing handler of event " + id + " is named: " + failures);
        }
        World.ThrowOnWorldLoad = false;
        Require(World.CompletionNotifications == 4, "each handler ran once");
        Require(Rejects(typeof(BootTrace).GetMethod("NotifySavedWorld", statics),
            new object[] { typeof(InvalidSaveNotification), 10u, new object[] { 3u } }), "a missing handler still stops the load");
    }

    // The close button of the window reaches the game as the event of the original engine.
    private static void VerifyQuitNotification()
    {
        var notify = typeof(BootTrace).GetMethod("NotifyQuit", BindingFlags.Static | BindingFlags.NonPublic);
        Require(notify != null, "the host can tell the game that its window is closed");
        notify.Invoke(null, new object[] { typeof(World) });
        Require(World.QuitNotifications == 1, "the game hears of the closed window once");
        Require(Rejects(notify, new object[] { typeof(InvalidSaveNotification) }), "a missing handler is reported");
    }

    // The menu's scripts hear that a save or a town did not open, and show their message.
    private static void VerifyFailedWorldNotification()
    {
        var notify = typeof(BootTrace).GetMethod("NotifyWorldFailed", BindingFlags.Static | BindingFlags.NonPublic);
        Require(notify != null, "the host can tell the game that a world did not open");
        notify.Invoke(null, new object[] { typeof(World) });
        Require(World.FailureNotifications == 1, "the game hears of the failed world once");
        Require(Rejects(notify, new object[] { typeof(InvalidSaveNotification) }), "a missing handler is reported");
    }

    private static class InvalidSaveNotification
    {
        private static void OnFinishedLoadingSaveGame(int count) { }
        private static void OnWorldLoadFinished() { }
    }

    private static class InvalidWorldNotification
    {
        private static void OnFinishedLoadingSaveGame(uint count) { }
        private static bool OnWorldLoadFinished() { return true; }
    }

    private sealed class StackProxy
    {
        internal object mSavedTaskContext;
        internal bool mResetSavedObject;
    }

    private static class StackManager
    {
        internal static object[] Slots;
        internal static readonly object Invalid = new object();
        internal static int Calls;

        private static bool LoadObjectStack(StackProxy proxy, int slot)
        {
            ++Calls;
            object context = Slots[slot];
            Slots[slot] = null;
            if (ReferenceEquals(context, Invalid))
            {
                proxy.mResetSavedObject = true;
                return false;
            }
            proxy.mSavedTaskContext = context;
            return true;
        }
    }

    private static void VerifySavedStackAttachment()
    {
        object context = new object();
        StackManager.Slots = new[] { null, StackManager.Invalid, context };
        var loader = typeof(BootTrace).GetNestedType("SavedStackLoader", BindingFlags.NonPublic);
        var flags = BindingFlags.Instance | BindingFlags.NonPublic;
        var instance = Activator.CreateInstance(loader, flags, null,
            new object[] { typeof(StackManager), typeof(StackProxy), StackManager.Slots, StackManager.Invalid }, null);
        var attach = loader.GetMethod("Attach", flags);
        var rejected = new StackProxy();
        var accepted = new StackProxy();
        attach.Invoke(instance, new object[] { 0, new StackProxy() });
        attach.Invoke(instance, new object[] { 1, rejected });
        attach.Invoke(instance, new object[] { 2, accepted });
        Require(StackManager.Calls == 3 && rejected.mResetSavedObject
            && ReferenceEquals(accepted.mSavedTaskContext, context) && StackManager.Slots[2] == null,
            "every indexed binding calls the stock stack loader, including empty slots");
    }

    private static void VerifySavedInitializationOrder()
    {
        var order = typeof(BootTrace).GetMethod("GetSavedInitializationOrder",
            BindingFlags.Static | BindingFlags.NonPublic);
        Require(order != null, "the diagnostic saved initialization ordering is available");
        Require(((ulong[])order.Invoke(null, new object[] { new ulong[0] })).Length == 0,
            "an empty binding stream has no initialization entries");

        const ulong three = 0xfedcba9800000003;
        const ulong eight = 0x100000008;
        const ulong otherThree = 0x200000003;
        const ulong seven = 0x300000007;
        var bound = new[] { three, eight, otherThree, 2UL, seven };
        var actual = (ulong[])order.Invoke(null, new object[] { bound });
        Require(actual.Length == 5 && actual[0] == seven && actual[1] == 2
            && actual[2] == otherThree && actual[3] == three && actual[4] == eight,
            "initialization order uses the low GUID word while preserving both colliding GUIDs and rehash order");
    }

    private static void VerifySavedQuery()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        var type = typeof(BootTrace);
        var query = type.GetMethod("FindSavedQuery", statics);
        var queryCount = type.GetMethod("CountSavedQuery", statics);
        Require(query != null, "typed query callback is available");
        Require(queryCount != null, "typed count callback is available");
        var scopeField = type.GetField("postLoadProxyScope", statics);
        var scopeType = scopeField.FieldType;
        var first = new DerivedQueryTarget();
        var second = new QueryTarget();
        var promoted = new Dictionary<ulong, object>
        {
            { ulong.MaxValue, new QueryProxy(first) },
            { 2, new QueryProxy(second) },
            { 3, new QueryProxy(new object()) },
        };
        var staged = new Dictionary<ulong, object>(promoted)
        {
            { 4, new QueryProxy(new QueryTarget()) },
            { 5, new QueryProxy(new object()) },
        };
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var scope = Activator.CreateInstance(scopeType, instance, null,
            new object[] { staged, typeof(QueryProxy).GetProperty("Target") }, null);
        scopeType.GetField("Promoted", instance).SetValue(scope, promoted);
        scopeField.SetValue(null, scope);
        try
        {
            int status;
            var result = InvokeQuery(query, typeof(QueryTarget), 8, out status, 2, 90, ulong.MaxValue, 3, 4, 4, 2, 5);
            Require(status == 1 && result != null && result.GetType() == typeof(QueryTarget[]),
                "matching staged entries keep a query unresolved without joining its typed result");
            Require(result.Length == 3 && ReferenceEquals(result.GetValue(0), second)
                && ReferenceEquals(result.GetValue(1), first) && ReferenceEquals(result.GetValue(2), second),
                "query preserves resolved identity, order and duplicate entries");
            Require((uint)InvokeQueryCallback(queryCount, typeof(QueryTarget), 7, out status,
                2, 90, ulong.MaxValue, 3, 4, 2, 5) == 3 && status == 1,
                "count matches the result and preserves unresolved candidates");
            Require((uint)InvokeQueryCallback(queryCount, typeof(DerivedQueryTarget), 3, out status,
                2, 90, ulong.MaxValue, 4, 5) == 1 && status == 0,
                "count ignores unsuitable types and missing identifiers");
            Require((uint)InvokeQueryCallback(queryCount, typeof(QueryTarget), 0, out status,
                ulong.MaxValue) == 0 && status == 1,
                "count distinguishes unresolved matches from an empty result");
            Require((uint)InvokeQueryCallback(queryCount, typeof(QueryTarget), 2, out status,
                3, 90, 5) == 0 && status == 0, "count accepts a verified empty result");

            result = InvokeQuery(query, typeof(DerivedQueryTarget), 3, out status, 2, 90, ulong.MaxValue, 4, 5);
            Require(status == 0 && result != null && result.GetType() == typeof(DerivedQueryTarget[])
                && result.Length == 1 && ReferenceEquals(result.GetValue(0), first),
                "other types and missing GUIDs do not make the requested type unresolved");
            result = InvokeQuery(query, typeof(QueryTarget), 2, out status, 2, 2, ulong.MaxValue, 4, 5);
            Require(status == 1 && result != null && result.GetType() == typeof(QueryTarget[])
                && result.Length == 2 && ReferenceEquals(result.GetValue(0), second)
                && ReferenceEquals(result.GetValue(1), second),
                "typed uncertain rows stay unresolved even when registered and never enter the result");
            Require(InvokeQuery(query, typeof(QueryTarget), 2, out status, 3, 90, 5) == null && status == 0,
                "settled queries without typed matches return null");
            Require(InvokeQuery(query, typeof(QueryTarget), 0, out status, ulong.MaxValue) == null && status == 1,
                "an uncertain typed match without confirmed results returns null with an unresolved status");
            Require(InvokeQuery(query, typeof(QueryTarget), 1, out status, 4) == null && status == 1,
                "a pending target is distinguishable from a settled empty query");
            Require((int)scopeType.GetField("QueriesWaitingForSavedPostLoad", instance).GetValue(scope) == 4,
                "a query counts one saved post-load dependency even with multiple matching staged entries");
            Require((string)scopeType.GetField("FirstSavedPostLoadQuery", instance).GetValue(scope)
                == typeof(QueryTarget).FullName + " GUID 0000000000000004",
                "the diagnostics identify the first requested type and missing initialized proxy");
            Require((int)scopeType.GetField("QueriesWaitingForPlacement", instance).GetValue(scope) == 3,
                "unconfirmed placement of a registered target is counted separately");
            Require(InvokeQuery(query, null, 0, out status, 4) == null && status == 0,
                "a null requested type has no matches");
            Require(InvokeQuery(query, new object(), 1, out status, 4) == null && status == -1,
                "an opaque token for an object other than System.Type is rejected");
            Require(scopeType.GetField("LookupFailure", instance).GetValue(scope) is InvalidOperationException,
                "callback failure is retained by the saved scope");
            scopeType.GetField("InitializingSavedObjects", instance).SetValue(scope, true);
            result = InvokeQuery(query, typeof(QueryTarget), 2, out status, 4, 2);
            Require(status == 0 && result.Length == 1 && ReferenceEquals(result.GetValue(0), second),
                "staged saved objects are outside the active registry during the original initialization pass");
            Require(InvokeQuery(query, typeof(QueryTarget), -1, out status, 4) == null && status == -1,
                "a negative confirmed count is rejected");
            Require(InvokeQuery(query, typeof(QueryTarget), 2, out status, 4) == null && status == -1,
                "a confirmed count beyond the candidate buffer is rejected");
        }
        finally
        {
            scopeField.SetValue(null, null);
        }
    }

    private static Array InvokeQuery(MethodInfo query, object request, int confirmedCount,
        out int status, params ulong[] ids)
    {
        var result = (IntPtr)InvokeQueryCallback(query, request, confirmedCount, out status, ids);
        return (Array)OpaqueReferenceMarshaler.GetInstance(null).MarshalNativeToManaged(result);
    }

    private static object InvokeQueryCallback(MethodInfo query, object request, int confirmedCount,
        out int status, params ulong[] ids)
    {
        var marshaler = OpaqueReferenceMarshaler.GetInstance(null);
        IntPtr token = marshaler.MarshalManagedToNative(request);
        IntPtr rows = Marshal.AllocHGlobal(ids.Length * sizeof(ulong));
        try
        {
            for (int index = 0; index < ids.Length; ++index)
                Marshal.WriteInt64(rows, index * sizeof(ulong), unchecked((long)ids[index]));
            var args = new object[] { token, rows, ids.Length, confirmedCount, 42 };
            object result = query.Invoke(null, args);
            status = (int)args[4];
            return result;
        }
        finally
        {
            Marshal.FreeHGlobal(rows);
            marshaler.CleanUpNativeData(token);
        }
    }

    private class QueryTarget { }

    private sealed class DerivedQueryTarget : QueryTarget { }

    private sealed class QueryProxy : IDisposable
    {
        public int Disposals;
        public void Dispose() { ++Disposals; }
        private readonly object target;
        private readonly Action read;

        internal QueryProxy(object target, Action read = null)
        {
            this.target = target;
            this.read = read;
        }

        public object Target
        {
            get
            {
                if (read != null)
                    read();
                return target;
            }
        }
    }

    private static void VerifySavedSpatialTargets(Assembly fixture)
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var register = boot.GetMethod("RegisterSavedSpatialTargets", statics);
        Require(register != null, "human and little dog spatial registration is available");
        var scopeType = boot.GetField("postLoadProxyScope", statics).FieldType;
        var human = new Sim(new Household());
        human.SimDescription.mSimFlags = Sims3.SimIFace.CAS.CASAgeGenderFlags.Human
            | Sims3.SimIFace.CAS.CASAgeGenderFlags.PersonalFlag;
        var noComponent = new Sim(new Household());
        var other = new Sim(new Household());
        other.SimDescription.mSimFlags = Sims3.SimIFace.CAS.CASAgeGenderFlags.OtherSpecies;
        var dog = new Sim(new Household());
        const uint dogFlags = 0x80002501u;
        dog.SimDescription.mSimFlags = (Sims3.SimIFace.CAS.CASAgeGenderFlags)dogFlags;
        var dogWithoutComponent = new Sim(new Household());
        dogWithoutComponent.SimDescription.mSimFlags = Sims3.SimIFace.CAS.CASAgeGenderFlags.LittleDog;
        var proxies = new Dictionary<ulong, object>
        {
            { 1, new QueryProxy(human) },
            { 2, new QueryProxy(other) },
            { 3, new QueryProxy(new object()) },
            { 4, new QueryProxy(noComponent) },
            { 5, new QueryProxy(dog) },
            { 6, new QueryProxy(dogWithoutComponent) },
        };
        var scope = Activator.CreateInstance(scopeType, instance, null,
            new object[] { proxies, typeof(QueryProxy).GetProperty("Target") }, null);
        var humans = new HashSet<ulong>();
        Func<ulong, int> markHuman = guid =>
        {
            Require(humans.Add(guid), "one registration per human Sim");
            return guid == 1 ? 1 : 0;
        };
        var dogs = new Dictionary<ulong, uint>();
        Func<ulong, uint, int> markDog = (guid, flags) =>
        {
            dogs.Add(guid, flags);
            return guid == 5 ? 1 : 0;
        };
        register.Invoke(null, new object[] { fixture, scope, markHuman, markDog });
        Require(humans.SetEquals(new[] { 1UL, 4UL }), "only human Sims enter human shape registration");
        Require(dogs.Count == 2 && dogs[5] == dogFlags
            && dogs[6] == (uint)Sims3.SimIFace.CAS.CASAgeGenderFlags.LittleDog,
            "little dog registration receives the complete saved flags");
        var acceptHuman = new Func<ulong, int>(guid => 1);
        var failHuman = new Func<ulong, int>(guid => -1);
        var acceptDog = new Func<ulong, uint, int>((guid, flags) => 1);
        var failDog = new Func<ulong, uint, int>((guid, flags) => -1);
        Require(Rejects(register, new object[] { fixture, scope, failHuman, acceptDog }),
            "a human registration failure aborts save-scope initialization");
        Require(Rejects(register, new object[] { fixture, scope, acceptHuman, failDog }),
            "a little dog registration failure aborts save-scope initialization");
    }

    private static void VerifySavedSelection(Assembly fixture)
    {
        var probe = typeof(BootTrace).GetMethod("ProbeSavedFamilySelection",
            BindingFlags.Static | BindingFlags.NonPublic);
        Require(probe != null, "the saved family selection probe is available");
        var household = new Household();
        var otherHousehold = new Household();
        var actor = new Sim(household);
        var marker = new PlumbBob(actor);
        var proxy = new ScriptCore.ScriptProxy(marker);
        var proxies = new Dictionary<ulong, object> { { 100, proxy } };
        Require(Rejects(probe, new object[] { fixture, fixture, new Dictionary<ulong, object>(), household }),
            "report an absent saved selection marker");
        var unselected = new Dictionary<ulong, object> { { 100, new ScriptCore.ScriptProxy(new PlumbBob(null)) } };
        Require(Rejects(probe, new object[] { fixture, fixture, unselected, household }),
            "report an absent selected actor");
        Require(Rejects(probe, new object[] { fixture, fixture, proxies, otherHousehold }),
            "reject a selected actor outside the verified family");
        Require(Rejects(probe, new object[] { fixture, fixture, proxies, household }),
            "reject a selected actor missing from the member list");
        Require(proxy.PostLoads == 0 && Sim.ActiveActor == null,
            "resolve saved selection before invoking the original proxy");
        household.Add(actor.SimDescription);
        var registration = probe.Invoke(null, new object[] { fixture, fixture, proxies, household });
        Require(registration is KeyValuePair<ulong, object>, "the verified marker has a bound registration");
        var markerRegistration = (KeyValuePair<ulong, object>)registration;
        probe.Invoke(null, new object[] { fixture, fixture, proxies, household });
        Require(proxy.PostLoads == 1 && ReferenceEquals(Sim.ActiveActor, actor)
            && ReferenceEquals(Household.ActiveHousehold, household)
            && markerRegistration.Key == 100 && ReferenceEquals(markerRegistration.Value, proxy),
            "the proxy must publish the existing actor and household");
        VerifySavedMarkerRegistration(proxies, markerRegistration);
    }

    private static void VerifySavedMarkerRegistration(Dictionary<ulong, object> proxies,
        KeyValuePair<ulong, object> markerRegistration)
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var scopeField = boot.GetField("postLoadProxyScope", statics);
        var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
            new object[] { proxies, markerRegistration.Value.GetType().GetProperty("Target") }, null);
        var lookup = boot.GetMethod("FindSavedProxy", statics);
        var publish = boot.GetMethod("PublishSavedProxies", statics);
        Require(publish != null, "saved proxy publication is available");
        scopeField.SetValue(null, scope);
        try
        {
            var laterProxy = new ScriptCore.ScriptProxy(new PlumbBob(null));
            proxies.Add(200, laterProxy);
            var marshaler = OpaqueReferenceMarshaler.GetInstance(null);
            Func<ulong, int, object> resolve = (guid, preInit) => marshaler.MarshalNativeToManaged(
                (IntPtr)lookup.Invoke(null, new object[] { guid, preInit }));
            Require(resolve(100, 0) == null && ReferenceEquals(resolve(100, 1), markerRegistration.Value),
                "marker remains hidden from ordinary lookup before publication");
            publish.Invoke(null, new object[] { scope, new[] { markerRegistration } });
            Require(ReferenceEquals(resolve(100, 0), markerRegistration.Value) && resolve(200, 0) == null,
                "only the initialized marker is visible to ordinary lookup");
            publish.Invoke(null, new object[] { scope, new[] { new KeyValuePair<ulong, object>(200, laterProxy) } });
            Require(ReferenceEquals(resolve(100, 0), markerRegistration.Value) && ReferenceEquals(resolve(200, 0), laterProxy),
                "publishing more proxies retains the initialized marker");
        }
        finally
        {
            scopeField.SetValue(null, null);
        }
    }

    private static void VerifySavedPendingAdds()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var publish = boot.GetMethod("PublishSavedPendingAdds", statics);
        Require(publish != null, "saved PendingAdds publication is available");
        var scopeField = boot.GetField("postLoadProxyScope", statics);
        var lookup = boot.GetMethod("FindSavedProxy", statics);
        var proxies = new Dictionary<ulong, object>();
        var targets = new List<ulong>();
        foreach (ulong id in new ulong[] { 3, 1, 6 })
            proxies.Add(id, new QueryProxy(new QueryTarget(), () => targets.Add(id)));
        var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
            new object[] { proxies, typeof(QueryProxy).GetProperty("Target") }, null);
        const ulong createdId = 11;
        var created = new QueryProxy(new QueryTarget(), () => targets.Add(createdId));
        Type entryType = boot.GetNestedType("CreatedProxy", BindingFlags.NonPublic);
        var entry = Activator.CreateInstance(entryType, instance, null, new object[] { created }, null);
        entryType.GetField("Ready", instance).SetValue(entry, true);
        var createdRows = (IDictionary)scope.GetType().GetField("Created", instance).GetValue(scope);
        createdRows.Add(createdId, entry);
        var createdOrder = (List<ulong>)scope.GetType().GetField("CreatedOrder", instance).GetValue(scope);
        createdOrder.Add(createdId);
        var visited = new List<ulong>();
        var marshaler = OpaqueReferenceMarshaler.GetInstance(null);
        Func<ulong, int, object> resolve = (id, preInit) => marshaler.MarshalNativeToManaged(
            (IntPtr)lookup.Invoke(null, new object[] { id, preInit }));
        Action<ulong, object> register = (id, proxy) =>
        {
            Require(ReferenceEquals(proxies[id], proxy) && ReferenceEquals(resolve(id, 0), proxy),
                "task registration sees the same proxy already published for the current entry");
            Require(targets[targets.Count - 1] == id, "Target is read before task registration");
            if (id == 6)
                Require(resolve(1, 0) == null, "a later bucket row remains staged during registration");
            visited.Add(id);
        };
        var order = new ulong[] { 3, 1, 6 };
        scopeField.SetValue(null, scope);
        try
        {
            Require(resolve(1, 0) == null && ReferenceEquals(resolve(1, 1), proxies[1]),
                "bound proxies are staged before PendingAdds");
            Require((int)publish.Invoke(null, new object[] { scope, order, register }) == 1
                && ReferenceEquals(resolve(createdId, 0), created),
                "PendingAdds retains the initialized factory proxy without registering it again");
            Require(visited.Count == 3 && visited[0] == 6 && visited[1] == 1 && visited[2] == 3,
                "PendingAdds follows the original hash buckets and reverses an insertion collision");
            Require(targets.Count == 4 && targets[0] == 6 && targets[1] == 1
                && targets[2] == createdId && targets[3] == 3,
                "a factory proxy participates in PendingAdds bucket traversal once");
            Require(Rejects(publish, new object[] { scope, order, register }) && visited.Count == 3,
                "PendingAdds cannot register an already published saved proxy twice");
        }
        finally
        {
            scopeField.SetValue(null, null);
        }
    }

    private static void VerifySavedPendingDeletion()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var scopeType = boot.GetNestedType("SavedProxyScope", BindingFlags.NonPublic);
        var barrierType = boot.Assembly.GetType("OpenHood.Compat.WorldReadyBarrier");
        var proxies = new Dictionary<ulong, object>
        {
            { 1UL, new QueryProxy(new QueryTarget()) },
            { 2UL, new QueryProxy(new QueryTarget()) }
        };
        var scope = Activator.CreateInstance(scopeType, instance, null,
            new object[] { proxies, typeof(QueryProxy).GetProperty("Target") }, null);
        var barrier = Activator.CreateInstance(barrierType, true);
        scopeType.GetField("Readiness", instance).SetValue(scope, barrier);
        barrierType.GetMethod("Block", instance).Invoke(barrier, null);
        foreach (ulong id in proxies.Keys)
            barrierType.GetMethod("AddSaved", instance).Invoke(barrier, new object[] { id });
        var remove = boot.GetMethod("RemoveBoundSavedProxy", statics);
        var lookup = boot.GetMethod("FindBoundSavedProxy", statics);
        object[] call = { scope, 1UL };
        Require((int)remove.Invoke(null, call) == 1 && (int)remove.Invoke(null, call) == 0,
            "a repeated destruction of a bound saved object changes the scope once");
        Require((int)barrierType.GetProperty("Pending", instance).GetValue(barrier, null) == 1,
            "saved deletion consumes exactly its own startup reservation");
        Require(lookup.Invoke(null, call) == null, "deleted saved proxies are no longer visible");
        Require(((QueryProxy)proxies[1UL]).Disposals == 0 && ((QueryProxy)proxies[2UL]).Disposals == 0,
            "a scope that is not active yet disposes nothing");
        var promoted = new List<ulong>();
        Action<ulong, object> register = (id, proxy) => promoted.Add(id);
        boot.GetMethod("PublishSavedPendingAdds", statics).Invoke(null,
            new object[] { scope, new ulong[] { 1UL, 2UL }, register });
        Require(promoted.Count == 1 && promoted[0] == 2, "PendingAdds skips the deleted saved proxy");
        var order = (List<ulong>)scopeType.GetField("Published", instance).GetValue(scope);
        Require(order.Count == 1 && order[0] == 2, "PendingAdds records only the objects it publishes");
        var published = boot.GetMethod("FindPublishedSavedProxy", statics);
        object[] second = { scope, 2UL };
        var before = scopeType.GetField("Promoted", instance).GetValue(scope);
        Require(published.Invoke(null, second) != null, "PendingAdds publishes the remaining saved proxy");
        Require((int)remove.Invoke(null, second) == 1 && (int)remove.Invoke(null, second) == 0,
            "a published saved object is destroyed once");
        Require(published.Invoke(null, second) == null && lookup.Invoke(null, second) == null,
            "a destroyed published proxy leaves the registry");
        Require(((Dictionary<ulong, object>)before).ContainsKey(2UL),
            "removal replaces the published snapshot instead of changing it in place");
    }

    private static void VerifySavedWorldLifetime()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var field = boot.GetField("postLoadProxyScope", statics);
        var unload = boot.GetMethod("ReleaseSavedObjects", statics);
        var tryUnload = boot.GetMethod("TryReleaseSavedObjects", statics);
        Require(unload != null, "prepared save registry supports explicit unload");
        var scope = Activator.CreateInstance(field.FieldType, instance, null,
            new object[] { new Dictionary<ulong, object>(), typeof(QueryProxy).GetProperty("Target") }, null);
        field.FieldType.GetField("Reader", instance).SetValue(scope, 42u);
        field.FieldType.GetField("Prepared", instance).SetValue(scope, true);
        var worker = new System.Threading.Thread(() => {});
        var workers = (Dictionary<ulong, System.Threading.Thread>)field.FieldType
            .GetField("Workers", instance).GetValue(scope);
        workers.Add(101, worker);
        field.SetValue(null, scope);
        try
        {
            Require(Rejects(typeof(ManagedTaskBridge).GetMethod("AdvanceTo"), new object[] { 0L }),
                "a prepared registry cannot dispatch simulation before scene readiness");
            Require((int)unload.Invoke(null, new object[] { 41u }) == 0
                && ReferenceEquals(field.GetValue(null), scope),
                "a stale reader cannot clear a prepared registry");
            Action<ulong, System.Threading.Thread> fails = (id, thread) =>
            {
                Require(id == 101 && ReferenceEquals(worker, thread), "only the owned worker is retired");
                throw new InvalidOperationException("Fixture worker retirement failed.");
            };
            Require((int)tryUnload.Invoke(null, new object[] { 42u, fails }) == 0
                && ReferenceEquals(field.GetValue(null), scope),
                "failed retirement keeps the same registry for retry");
            Require((int)unload.Invoke(null, new object[] { 42u }) == 1 && field.GetValue(null) == null,
                "explicit unload clears the registry belonging to the exact reader");
            Require((int)unload.Invoke(null, new object[] { 42u }) == 0, "duplicate unload has no effect");
        }
        finally
        {
            field.SetValue(null, null);
        }
    }

    private static void VerifyWorldReadyBarrier()
    {
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        Type barrierType = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.WorldReadyBarrier");
        Require(barrierType != null, "world-ready barrier exists");
        object barrier = Activator.CreateInstance(barrierType, true);
        Func<string, object[], object> call = (name, args) => barrierType.GetMethod(name, instance)
            .Invoke(barrier, args);
        Func<int> pending = () => (int)barrierType.GetProperty("Pending", instance).GetValue(barrier, null);
        call("Block", new object[0]);
        call("ObserveDeferredCatalogChanges", new object[] { 0 });
        call("AddSaved", new object[] { 11UL });
        call("AddCreated", new object[] { 12UL, true });
        call("AddCreated", new object[] { 13UL, false });
        call("AddSaved", new object[] { 11UL });
        Require(pending() == 2, "only distinct saved or blocked deferred objects count");
        call("CompletePublished", new object[] { new ulong[] { 11, 11, 13 } });
        Require(pending() == 1, "publication consumes each counted object once");
        call("Remove", new object[] { 12UL });
        Require(pending() == 0, "removing a pending creation does not leave readiness blocked");
        call("Unblock", new object[0]);
        Require(pending() == -1, "clearing the last barrier claims the signed native sentinel");
        Require(!(bool)call("TryTakeSignal", new object[] { false, true })
            && !(bool)call("TryTakeSignal", new object[] { true, false }),
            "an unconfirmed event 10 or incomplete source coverage cannot dispatch event 7");
        call("AddSaved", new object[] { 15UL });
        Require(pending() == -1 && (bool)call("TryTakeSignal", new object[] { true, true })
            && !(bool)call("TryTakeSignal", new object[] { true, true }),
            "negative readiness ignores adds and queues event 7 only once");

        call("Block", new object[0]);
        call("AddSaved", new object[] { 1UL });
        call("Unblock", new object[0]);
        call("AddCreated", new object[] { 2UL, true });
        Require(pending() == 1, "deferred creations after unblock do not add to the startup barrier");
        call("Remove", new object[] { 1UL });
        Require(pending() == -1, "cancelling the last counted object after unblock can make the barrier ready");
        call("Rollback", new object[0]);
        Require(!(bool)call("TryTakeSignal", new object[] { true, true }),
            "rollback discards a queued signal");

        foreach (int missingOrDeferred in new[] { -1, 1 })
        {
            barrier = Activator.CreateInstance(barrierType, true);
            call("Block", new object[0]);
            call("ObserveDeferredCatalogChanges", new object[] { missingOrDeferred });
            call("Unblock", new object[0]);
            Require(pending() == -1 && !(bool)call("TryTakeSignal", new object[] { true, true }),
                "unknown or unprocessed deferred catalog changes prevent world readiness");
        }

        barrier = Activator.CreateInstance(barrierType, true);
        call("Block", new object[0]);
        barrierType.GetField("pending", instance).SetValue(barrier, int.MaxValue);
        call("AddSaved", new object[] { 1UL });
        call("Unblock", new object[0]);
        Require(pending() == int.MinValue && !(bool)call("TryTakeSignal", new object[] { true, true }),
            "signed overflow does not look like a completed native barrier");
    }

    private static void VerifySavedWorldActivation()
    {
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var assembly = typeof(BootTrace).Assembly;
        var barrierType = assembly.GetType("OpenHood.Compat.WorldReadyBarrier", true);
        var activationType = assembly.GetType("OpenHood.Compat.SavedWorldActivation", true);
        var activation = Activator.CreateInstance(activationType, true);
        var barrier = Activator.CreateInstance(barrierType, true);
        var notify = activationType.GetMethod("Notify", instance);
        var confirm = activationType.GetMethod("ConfirmLive", instance);
        var pending = activationType.GetProperty("ScenePending", instance);
        var notifications = new List<uint>();
        Action<uint> saveFinished = count => { notifications.Add(10); notifications.Add(count); };
        Action worldFinished = () => notifications.Add(7);
        Func<long, bool, bool> activate = (payload, producer) => (bool)notify.Invoke(activation,
            new object[] { barrier, payload, producer, saveFinished, worldFinished });
        Action<string, object[]> updateBarrier = (name, args) => barrierType.GetMethod(name, instance)
            .Invoke(barrier, args);

        updateBarrier("Block", new object[0]);
        updateBarrier("ObserveDeferredCatalogChanges", new object[] { 0 });
        updateBarrier("AddSaved", new object[] { 42UL });
        updateBarrier("Unblock", new object[0]);
        Require(!activate(0, true) && notifications.Count == 0,
            "unpublished saved objects prevent notifications");
        updateBarrier("CompletePublished", new object[] { new ulong[] { 42 } });
        Require(!activate(-1, true) && !activate(0, false) && notifications.Count == 0,
            "unknown substitution counts and missing frame producers retain the prepared state");

        var household = new object();
        Require(activate(268, true) && notifications.Count == 3
            && notifications[0] == 10 && notifications[1] == 268 && notifications[2] == 7
            && !activate(268, true) && (bool)pending.GetValue(activation, null),
            "the two original notifications are delivered once, in order, with the verified count");
        Require(!(bool)confirm.Invoke(activation, new object[] { false, household, household })
            && (bool)pending.GetValue(activation, null),
            "notifications alone leave the world awaiting the original live state");
        bool rejected = false;
        try { confirm.Invoke(activation, new object[] { true, household, new object() }); }
        catch (TargetInvocationException error) { rejected = error.InnerException is InvalidOperationException; }
        Require(rejected && (bool)pending.GetValue(activation, null),
            "the live state must select the exact restored household");
        Require((bool)confirm.Invoke(activation, new object[] { true, household, household })
            && !(bool)pending.GetValue(activation, null)
            && !(bool)confirm.Invoke(activation, new object[] { true, household, household }),
            "the original live state confirms activation once");

        foreach (int changes in new[] { -1, 1 })
        {
            activation = Activator.CreateInstance(activationType, true);
            barrier = Activator.CreateInstance(barrierType, true);
            updateBarrier("Block", new object[0]);
            updateBarrier("ObserveDeferredCatalogChanges", new object[] { changes });
            updateBarrier("Unblock", new object[0]);
            Require(!activate(0, true) && notifications.Count == 3,
                "unknown or pending deferred catalog work prevents activation");
        }
    }

    private sealed class CatalogTask
    {
        public object Target { get { return this; } }
        public int Calls;
        public void Simulate() { ++Calls; }
    }

    private static void VerifyCatalogTaskPublication()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var current = boot.GetField("postLoadProxyScope", statics);
        var complete = boot.GetMethod("CompleteCreatedProxy", statics);
        var publish = boot.GetMethod("PublishSavedPendingAdds", statics);
        Require(complete != null, "the catalog factory publishes initialized tasks");
        var scope = Activator.CreateInstance(current.FieldType, instance, null,
            new object[] { new Dictionary<ulong, object>(), typeof(CatalogTask).GetProperty("Target") }, null);
        Type entryType = boot.GetNestedType("CreatedProxy", BindingFlags.NonPublic);
        var rows = (IDictionary)scope.GetType().GetField("Created", instance).GetValue(scope);
        var workers = (IDictionary)scope.GetType().GetField("Workers", instance).GetValue(scope);
        var tasks = new Dictionary<ulong, CatalogTask>();
        current.SetValue(null, scope);
        try
        {
            for (int execution = 0; execution <= 5; ++execution)
            {
                ulong id = (ulong)(80 + execution);
                var proxy = new CatalogTask();
                tasks.Add(id, proxy);
                var row = Activator.CreateInstance(entryType, instance, null, new object[] { proxy }, null);
                rows.Add(id, row);
                object[] args = { scope, id, row, execution };
                bool valid = execution >= 1 && execution <= 4;
                Require((bool)complete.Invoke(null, args) == valid, "honor the creation execute type");
                Require((bool)entryType.GetField("Ready", instance).GetValue(row) == valid,
                    "a failed creation is not visible");
                Require(!(bool)complete.Invoke(null, args), "a second publication is rejected");
            }
            var calls = new HashSet<ulong>();
            Action<ulong, object> register = (id, proxy) =>
            {
                Require(calls.Add(id) && ReferenceEquals(proxy, tasks[id]), "one registration of the original proxy");
            };
            Require((int)publish.Invoke(null, new object[] { scope, new ulong[0], register }) == 4,
                "only successful creations are published");
            Require(calls.SetEquals(new ulong[] { 82, 83, 84 }) && workers.Count == 0,
                "the initial pass registers only executable proxies");
            foreach (var task in tasks.Values)
                Require(task.Calls == 0, "creation cannot execute Simulate inline");
        }
        finally { current.SetValue(null, null); }
    }

    private sealed class CreationFixture
    {
        internal Action During;
        public void PostLoad() { During(); }
        public bool CreateLogic(string name)
        {
            During();
            return name == "valid";
        }
    }

    private static void VerifyCreationReports()
    {
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var observer = typeof(BootTrace).GetNestedType("ScriptErrorObserver", BindingFlags.NonPublic);
        var create = observer.GetMethod("CreateLogic", instance);
        Require(create != null, "observe a script error even when creation returns success");
        var api = typeof(CreationFixture).GetMethod("CreateLogic");
        Func<CreationFixture, string, ulong, bool> invoke = (proxy, name, guid) =>
            (bool)create.Invoke(Activator.CreateInstance(observer, instance, null, new object[] { proxy }, null),
                new object[] { api, name, guid });
        var parent = new CreationFixture();
        var child = new CreationFixture();
        int forwarded = 0;
        Action<object, Exception> existing = (source, error) => ++forwarded;
        ScriptCore.ExceptionTrap.OnScriptError = existing;
        var previous = Console.Error;
        var output = new System.IO.StringWriter();
        try
        {
            Console.SetError(output);
            child.During = () =>
            {
                ScriptCore.ExceptionTrap.OnScriptError(new object(), new Exception("unrelated"));
                ScriptCore.ExceptionTrap.OnScriptError(child, new Exception("child cause"));
            };
            parent.During = () =>
            {
                Require(!invoke(child, "invalid", 2), "retain a false creation result");
                ScriptCore.ExceptionTrap.OnScriptError(parent, new Exception("parent cause"));
            };
            Require(invoke(parent, "valid", 0xbc00000000000001), "retain a true creation result");
            string text = output.ToString();
            Require(forwarded == 3 && text.Contains("child cause") && text.Contains("parent cause")
                && !text.Contains("unrelated") && text.Contains("BC00000000000001") && text.Contains("0000000000000002"),
                "report the current proxy with its complete identifier and preserve stock listeners");
            parent.During = () => { throw new ArgumentException("failed init"); };
            bool threw = false;
            try { invoke(parent, "valid", 3); }
            catch (TargetInvocationException ex) { threw = ex.GetBaseException() is ArgumentException; }
            Require(threw && ScriptCore.ExceptionTrap.OnScriptError == existing,
                "detach the temporary observer on an exceptional exit");
            Action<object, Exception> added = (source, error) => forwarded += 10;
            var savedCause = new InvalidOperationException("saved cause");
            parent.During = () =>
            {
                ScriptCore.ExceptionTrap.OnScriptError += added;
                ScriptCore.ExceptionTrap.OnScriptError(parent, savedCause);
            };
            bool reported = false;
            try
            {
                observer.GetMethod("PostLoad", instance).Invoke(
                    Activator.CreateInstance(observer, instance, null, new object[] { parent }, null), null);
            }
            catch (TargetInvocationException ex) { reported = ex.GetBaseException() == savedCause; }
            Require(reported && forwarded == 14 && ScriptCore.ExceptionTrap.OnScriptError == existing + added,
                "surface saved proxy errors without dropping listeners registered inside PostLoad");
        }
        finally
        {
            Console.SetError(previous);
            ScriptCore.ExceptionTrap.OnScriptError = null;
        }
    }

    private static void VerifyCreatedProxyRegistration()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var scopeField = boot.GetField("postLoadProxyScope", statics);
        var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
            new object[] { new Dictionary<ulong, object>(), typeof(QueryProxy).GetProperty("Target") }, null);
        var lookup = boot.GetMethod("FindSavedProxy", statics);
        var remove = boot.GetMethod("RemoveSavedObjectProxy", statics);
        var query = boot.GetMethod("FindSavedQuery", statics);
        var created = (IDictionary)scope.GetType().GetField("Created", instance).GetValue(scope);
        Type entryType = boot.GetNestedType("CreatedProxy", BindingFlags.NonPublic);
        var target = new QueryTarget();
        var proxy = new QueryProxy(target);
        var entry = Activator.CreateInstance(entryType, instance, null, new object[] { proxy }, null);
        const ulong guid = 4242;
        created.Add(guid, entry);
        scopeField.SetValue(null, scope);
        try
        {
            var marshaler = OpaqueReferenceMarshaler.GetInstance(null);
            Func<int, object> resolve = preInit => marshaler.MarshalNativeToManaged(
                (IntPtr)lookup.Invoke(null, new object[] { guid, preInit }));
            Require(resolve(0) == null && ReferenceEquals(resolve(1), proxy),
                "a created proxy is available on the initialization path before publication");
            int status;
            Require(InvokeQuery(query, typeof(QueryTarget), 1, out status, guid) == null && status == 1,
                "an initializing target is unresolved in an ordinary query");
            Require((int)scope.GetType().GetField("QueriesWaitingForCreatedProxy", instance).GetValue(scope) == 1,
                "diagnostics distinguish an initializing creation from a staged saved proxy");

            entryType.GetField("Ready", instance).SetValue(entry, true);
            Require(ReferenceEquals(resolve(0), proxy) && ReferenceEquals(resolve(1), proxy),
                "publication keeps the exact initialized proxy on both lookup paths");
            var result = InvokeQuery(query, typeof(QueryTarget), 1, out status, guid);
            Require(status == 0 && result != null && ReferenceEquals(result.GetValue(0), target),
                "a published creation contributes its exact target to a typed query");
            Require((int)remove.Invoke(null, new object[] { guid }) == 1 && resolve(0) == null
                && resolve(1) == null && (int)remove.Invoke(null, new object[] { guid }) == 0,
                "retiring a creation removes both lookup paths");
        }
        finally
        {
            scopeField.SetValue(null, null);
        }
    }

    public interface ICreatedLogic
    {
        CreatedLogicProxy Proxy { get; set; }
    }

    // The least a script needs. It is no game object, like the Sim of Create a Sim.
    private sealed class PlainLogic : ICreatedLogic
    {
        public CreatedLogicProxy Proxy { get; set; }
    }

    public sealed class CreatedLogicProxy : IDisposable
    {
        internal static Action During;
        public Sims3.SimIFace.ObjectGuid ObjectId { get; set; }
        public ICreatedLogic Target { get; private set; }
        public int ExecuteType { get { return 1; } }

        public bool CreateLogic(string name)
        {
            if (name == "Refuses") return false;
            if (name == "Throws") throw new FormatException("constructor");
            Target = name == "Empty" ? null : new PlainLogic { Proxy = name == "Foreign" ? null : this };
            if (name == "Moves") ObjectId = new Sims3.SimIFace.ObjectGuid(1);
            if (name == "Leaves") During();
            return true;
        }

        public void Dispose() { Target = null; }
    }

    // The original keeps every script whose CreateLogic answers true.
    private static void VerifyCreatedScriptLogic()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var scopeField = boot.GetField("postLoadProxyScope", statics);
        var create = boot.GetMethod("CreateSavedObjectProxy", statics);
        var remove = boot.GetMethod("RemoveSavedObjectProxy", statics);
        const ulong guid = 0xCA50000000000001;
        Func<string, KeyValuePair<int, string>> run = name =>
        {
            var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
                new object[] { new Dictionary<ulong, object>(), typeof(CreatedLogicProxy).GetProperty("Target") }, null);
            scopeField.SetValue(null, scope);
            byte[] text = System.Text.Encoding.UTF8.GetBytes(name);
            IntPtr bytes = Marshal.AllocHGlobal(text.Length);
            try
            {
                Marshal.Copy(text, 0, bytes, text.Length);
                int answer = (int)create.Invoke(null, new object[] { guid, bytes, new UIntPtr((uint)text.Length) });
                var error = (Exception)scope.GetType().GetField("LookupFailure", instance).GetValue(scope);
                var created = (IDictionary)scope.GetType().GetField("Created", instance).GetValue(scope);
                Require(created.Contains(guid) == (answer == 1), "only a created object stays registered: " + name);
                return new KeyValuePair<int, string>(answer, error == null ? null : error.Message);
            }
            finally
            {
                Marshal.FreeHGlobal(bytes);
                scopeField.SetValue(null, null);
            }
        };
        var plain = run("Plain");
        Require(plain.Key == 1 && plain.Value == null, "a script that is no game object is created: " + plain.Value);
        var refused = run("Refuses");
        Require(refused.Key == 0 && refused.Value == null, "a refused script leaves no object and no failure");
        CreatedLogicProxy.During = () => remove.Invoke(null, new object[] { guid });
        var left = run("Leaves");
        Require(left.Key == 0 && left.Value == null, "a script can destroy its own object: " + left.Value);
        var thrown = run("Throws");
        Require(thrown.Key == 0 && thrown.Value == null, "a failed script does not end the session: " + thrown.Value);
        string failures = System.Text.Encoding.UTF8.GetString(BootTrace.ScriptFailureReport());
        Require(failures.Contains("creation of Throws System.FormatException 1"), "it is named and counted: " + failures);
        foreach (var check in new[] { "Empty:no script", "Foreign:another proxy", "Moves:another object" })
        {
            string name = check.Split(':')[0];
            var broken = run(name);
            Require(broken.Key == 0 && broken.Value != null && broken.Value.Contains(check.Split(':')[1])
                && broken.Value.Contains(name) && broken.Value.Contains("CA50000000000001"),
                "the failure names class, object and check: " + broken.Value);
        }
    }

    // Restored and new scripts share one list in file order, whatever table they came from.
    private static void VerifyNewGameScriptOrder()
    {
        var read = typeof(BootTrace).GetMethod("ReadNewScripts", BindingFlags.Static | BindingFlags.NonPublic);
        const int size = 24;
        IntPtr rows = Marshal.AllocHGlobal(3 * size), name = Marshal.StringToHGlobalAnsi("Game.LotScript");
        Action<int, ulong, int, int> row = (index, guid, length, before) =>
        {
            IntPtr at = IntPtr.Add(rows, index * size);
            Marshal.WriteInt64(at, unchecked((long)guid));
            Marshal.WriteIntPtr(at, 8, name);
            Marshal.WriteInt32(at, 16, length);
            Marshal.WriteInt32(at, 20, before);
        };
        try
        {
            row(0, 30, 14, 0);
            row(1, 31, 4, 1);
            row(2, 32, 14, 1);
            var bound = new ulong[] { 7, 8 };
            var args = new object[] { rows, 3, bound, null };
            var order = (ulong[])read.Invoke(null, args);
            Require(string.Join(",", Array.ConvertAll(order, id => id.ToString())) == "30,7,31,32,8",
                "new scripts keep their place between the restored ones");
            var classes = (Dictionary<ulong, string>)args[3];
            Require(classes.Count == 3 && classes[30] == "Game.LotScript" && classes[31] == "Game",
                "each new script keeps its class");
            args = new object[] { IntPtr.Zero, 0, bound, null };
            Require(((ulong[])read.Invoke(null, args)).Length == 2, "a world can have nothing to create");
            row(2, 7, 14, 1);
            Require(Rejects(read, new object[] { rows, 3, bound, null }), "an object cannot be restored and created");
            row(2, 32, 14, 0);
            Require(Rejects(read, new object[] { rows, 3, bound, null }), "the file order cannot go back");
            row(2, 32, 14, 3);
            Require(Rejects(read, new object[] { rows, 3, bound, null }), "a row cannot follow more bindings than exist");
        }
        finally
        {
            Marshal.FreeHGlobal(rows);
            Marshal.FreeHGlobal(name);
        }
    }

    private static class GroupManager
    {
        internal static readonly List<ulong> Groups = new List<ulong>();

        private static void StaticCreateObjectGroup(ulong id)
        {
            Groups.Add(id);
            if (id == 11) throw new InvalidOperationException("handler");
        }
    }

    // A lot of a world file has no managed group, so the scripts make one for each.
    private static void VerifyNewGameGroups()
    {
        var create = typeof(BootTrace).GetMethod("CreateObjectGroups", BindingFlags.Static | BindingFlags.NonPublic);
        IntPtr lots = Marshal.AllocHGlobal(40);
        try
        {
            WriteRow(lots, 0, 11, 1, 0);
            WriteRow(lots, 16, 12, 1, 0);
            Marshal.WriteInt64(lots, 32, 13);
            create.Invoke(null, new object[] { typeof(GroupManager), 5ul, lots, 2, IntPtr.Add(lots, 32), 1 });
            Require(string.Join(",", Array.ConvertAll(GroupManager.Groups.ToArray(), id => id.ToString())) == "5,11,12,13",
                "the global layer comes first, a failed handler does not stop the next lot, and a layer has a group too");
        }
        finally { Marshal.FreeHGlobal(lots); }
    }

    private sealed class NewScriptProxy
    {
        internal static readonly List<string> Calls = new List<string>();
        public Sims3.SimIFace.ObjectGuid ObjectId { get; internal set; }
        public object Target { get; private set; }
        internal object mSavedTaskContext = null;

        private static bool RestoreObjectStack(ulong id) { return false; }

        internal bool CreateLogic(string name)
        {
            Calls.Add(ObjectId.mValue + " " + name);
            if (name == "Throws") throw new InvalidOperationException("constructor");
            Target = name;
            return name != "Refuses";
        }

        public void PostLoad() { Calls.Add(ObjectId.mValue + " loaded"); }
    }

    // The original notes a script that does not start and goes on with the next object.
    private static void VerifyNewGameScripts()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var boot = typeof(BootTrace);
        var scopeField = boot.GetField("postLoadProxyScope", statics);
        var restored = new NewScriptProxy { ObjectId = new Sims3.SimIFace.ObjectGuid(7) };
        var proxies = new Dictionary<ulong, object> { { 7, restored } };
        var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
            new object[] { proxies, typeof(NewScriptProxy).GetProperty("Target") }, null);
        var barrierType = boot.Assembly.GetType("OpenHood.Compat.WorldReadyBarrier", true);
        var barrier = Activator.CreateInstance(barrierType, true);
        scope.GetType().GetField("Readiness", instance).SetValue(scope, barrier);
        var classes = new Dictionary<ulong, string> { { 30, "Throws" }, { 31, "Works" }, { 32, "Refuses" }, { 33, "Destroyed" } };
        scope.GetType().GetField("NewScripts", instance).SetValue(scope, classes);
        barrierType.GetMethod("Block", instance).Invoke(barrier, null);
        foreach (ulong id in classes.Keys)
            barrierType.GetMethod("AddCreated", instance).Invoke(barrier, new object[] { id, true });
        barrierType.GetMethod("Unblock", instance).Invoke(barrier, null);
        var start = boot.GetMethod("StartWorldScript", statics);
        var restore = typeof(NewScriptProxy).GetMethod("RestoreObjectStack", statics);
        Func<ulong, bool> run = id => (bool)start.Invoke(null, new object[] { scope, restore, id, classes, 0, 4 });
        scopeField.SetValue(null, scope);
        try
        {
            var remove = boot.GetMethod("RemoveSavedObjectProxy", statics);
            Func<ulong, int> destroy = id => (int)remove.Invoke(null, new object[] { id });
            Require(destroy(33) == 1 && destroy(33) == 0 && destroy(99) == 0,
                "an object can be destroyed once before its script is created");
            Require(!run(30) && run(7) && run(31) && !run(32) && !run(33), "only the working scripts start");
            Require(string.Join(",", NewScriptProxy.Calls.ToArray()) == "30 Throws,7 loaded,31 Works,32 Refuses",
                "each object starts at its turn, a restored one through its post-load");
            Require(proxies.Count == 2 && proxies.ContainsKey(31), "a script that did not start leaves its object");
            var order = (ulong[])boot.GetMethod("WithoutFailedScripts", statics)
                .Invoke(null, new object[] { scope, new ulong[] { 30, 7, 31, 32, 33 } });
            Require(order.Length == 2 && order[0] == 7 && order[1] == 31, "only started scripts are published");
            barrierType.GetMethod("CompletePublished", instance).Invoke(barrier, new object[] { order });
            Require((int)barrierType.GetProperty("Pending", instance).GetValue(barrier, null) == -1,
                "no failed script holds the world back");
            string failures = System.Text.Encoding.UTF8.GetString(BootTrace.ScriptFailureReport());
            Require(failures.Contains("start of Throws System.InvalidOperationException 1"),
                "the failed class is named: " + failures);
            var output = Console.Out;
            foreach (bool newGame in new[] { true, false })
            {
                scope.GetType().GetField("NewGame", instance).SetValue(scope, newGame);
                var log = new System.IO.StringWriter();
                Console.SetOut(log);
                try { boot.GetMethod("ReportFailedScripts", statics).Invoke(null, new object[] { scope }); }
                finally { Console.SetOut(output); }
                Require(log.ToString().Contains("scripts of the " + (newGame ? "new game" : "loaded save")
                    + " that did not start ("), "the log names what was started: " + log);
            }
        }
        finally { scopeField.SetValue(null, null); }
    }

    private sealed class HomeFixture
    {
        public ulong mLotId;
    }

    // The game saves without a played household and with one that has no lot.
    private static void VerifyFirstLot()
    {
        const BindingFlags statics = BindingFlags.Static | BindingFlags.NonPublic;
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var scopeField = typeof(BootTrace).GetField("postLoadProxyScope", statics);
        var scope = Activator.CreateInstance(scopeField.FieldType, instance, null,
            new object[] { new Dictionary<ulong, object>(), typeof(NewScriptProxy).GetProperty("Target") }, null);
        scope.GetType().GetField("StartLot", instance).SetValue(scope, 5UL);
        Func<object, ulong> lot = household =>
        {
            scope.GetType().GetField("Household", instance).SetValue(scope, household);
            return (ulong)typeof(BootTrace).GetMethod("SavedHouseholdLot", statics).Invoke(null, null);
        };
        scopeField.SetValue(null, scope);
        try
        {
            Require(lot(new HomeFixture { mLotId = 9 }) == 9, "the first frames show the home");
            Require(lot(new HomeFixture()) == 5 && lot(null) == 5, "and without one the first lot of the world");
        }
        finally { scopeField.SetValue(null, null); }

        typeof(BootTrace).GetMethod("StartLikeTheMenu", statics).Invoke(null, new object[] { typeof(ForcedStart) });
        Require(!ForcedStart.ForceStateChange, "a save without a home is not forced into the live mode");
    }

    private static class ForcedStart
    {
        static ForcedStart() { ForceStateChange = true; }
        public static bool ForceStateChange { get; set; }
    }

    private static void VerifyNewGameConfirmation()
    {
        const BindingFlags instance = BindingFlags.Instance | BindingFlags.NonPublic;
        var assembly = typeof(BootTrace).Assembly;
        var type = assembly.GetType("OpenHood.Compat.SavedWorldActivation", true);
        var activation = Activator.CreateInstance(type, true);
        var barrierType = assembly.GetType("OpenHood.Compat.WorldReadyBarrier", true);
        var barrier = Activator.CreateInstance(barrierType, true);
        Func<bool, bool> confirm = state => (bool)type.GetMethod("ConfirmWithoutHousehold", instance)
            .Invoke(activation, new object[] { state });
        Require(!confirm(true), "a state before the end of the load starts no game");
        barrierType.GetMethod("Block", instance).Invoke(barrier, null);
        barrierType.GetMethod("ObserveDeferredCatalogChanges", instance).Invoke(barrier, new object[] { 0 });
        barrierType.GetMethod("Unblock", instance).Invoke(barrier, null);
        Require((bool)type.GetMethod("Notify", instance).Invoke(activation,
            new object[] { barrier, 0L, true, new Action<uint>(count => { }), new Action(() => { }) }),
            "the loaded world hears its end");
        Require(!confirm(false) && confirm(true) && !confirm(true),
            "the choice of a household starts the game once, without a household");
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

    private static void CheckStartupProgress()
    {
        var method = typeof(BootTrace).GetMethod("NextStartupTick", BindingFlags.Static | BindingFlags.NonPublic);
        var next = (Func<long, byte, long>)Delegate.CreateDelegate(typeof(Func<long, byte, long>), method);
        long tick = 0;
        for (int i = 0; i < 25; ++i)
            tick = next(tick, 4);
        Require(tick == 0, "startup yields stay on the loader tick");
        Require(next(tick, 1) == 1 && next(1, 2) == 2 && next(2, 0) == 3,
            "startup completion and normal passes advance the clock");
        Require(next(3, 5) == 4 && next(4, 6) == 5,
            "a concurrent transition wins over a progress notification");
    }

    private static void Require(bool success, string scenario)
    {
        if (!success)
            throw new InvalidOperationException("Synthetic save check failed: " + scenario);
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

    public enum LotType
    {
        Residential,
        Commercial
    }

    public static class World
    {
        public static ObjectGuid GlobalObjectManagerId { get; set; }
        internal static Action<ulong, bool> LotAdded;
        internal static int CompletionNotifications;
        internal static int QuitNotifications, FailureNotifications;

        private static void OnQuitApp()
        {
            ++QuitNotifications;
        }

        internal static Action<string> ObjectEvent;

        private static void OnObjectLotUpdate(ulong objectId, ulong lotId, int level, int roomId)
        {
            ObjectEvent("lot " + objectId + " " + lotId + " " + level + " " + roomId);
        }

        private static void OnObjectPendingDestruction(ulong objectId, ulong lotId)
        {
            ObjectEvent("destroy " + objectId + " " + lotId);
        }

        private static void OnLotAdded(ulong lotId, bool editable)
        {
            if (lotId == ThrowOnLotAdded) throw new InvalidOperationException("handler");
            LotAdded(lotId, editable);
        }

        internal static string LotLoadEvents = "";
        internal static ulong ThrowOnLotAdded;
        internal static ulong ThrowOnLotType;

        public static LotType GetLotType(ulong lotId)
        {
            return lotId == 11 ? LotType.Commercial : LotType.Residential;
        }

        private static void OnLotTypeChanged(ulong lotId, int lotType)
        {
            if (lotId == ThrowOnLotType) throw new InvalidOperationException("handler");
            Sims3.Gameplay.Core.LotManager.GetLot(lotId).mLotType = (LotType)lotType;
            LotLoadEvents += lotId + "=" + lotType + " ";
        }

        private static void OnLotLevelInfoChange(ulong lotId)
        {
            LotLoadEvents += lotId + " levels ";
        }

        private static void OnLotBoundsChanged(ulong lotId)
        {
            LotLoadEvents += lotId + " bounds ";
        }

        private static void OnWorldLoadFailed() { ++FailureNotifications; }

        internal static bool ThrowOnWorldLoad;

        private static void WorldLoadEvent()
        {
            CompletionNotifications++;
            if (ThrowOnWorldLoad) throw new InvalidOperationException("handler");
        }

        private static void OnWorldLoadStarted() { WorldLoadEvent(); }
        private static void OnFinishedLoadingSaveGame(uint count) { WorldLoadEvent(); }
        private static void OnFinishedLoadingWorldFile() { WorldLoadEvent(); }
        private static void OnWorldLoadFinished() { WorldLoadEvent(); }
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
    public sealed class PlumbBob
    {
        private static PlumbBob sSingleton;
        private readonly Sim mSelectedActor;

        public PlumbBob(Sim selectedActor)
        {
            mSelectedActor = selectedActor;
        }

        public static Sim SelectedActor
        {
            get { return sSingleton == null ? null : sSingleton.mSelectedActor; }
        }

        public void Publish()
        {
            sSingleton = this;
        }
    }

    public class Lot
    {
        public readonly ulong mLotId;
        public LotType mLotType;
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
            lots.Clear();
            lots.Add(ulong.MaxValue, new Lot(ulong.MaxValue, false));
            World.LotAdded = (id, editable) => lots.Add(id, new Lot(id, editable));
        }

        public static Lot GetLot(ulong id)
        {
            Lot lot;
            return lots.TryGetValue(id, out lot) ? lot : null;
        }
    }
}

namespace Sims3.Gameplay.Actors
{
    public sealed class Sim
    {
        private readonly SimDescription mSimDescription;

        public Sim(Household household)
        {
            mSimDescription = new SimDescription(household, this);
        }

        public SimDescription SimDescription { get { return mSimDescription; } }
        public static Sim ActiveActor { get { return PlumbBob.SelectedActor; } }
        public Household Household { get { return mSimDescription.mHousehold; } }
        public void Simulate() { }
        public void DoInteraction() { }
    }
}

namespace Sims3.Gameplay.CAS
{
    public sealed class SimDescription
    {
        public readonly Household mHousehold;
        public readonly Sim mSim;
        public Sims3.SimIFace.CAS.CASAgeGenderFlags mSimFlags = Sims3.SimIFace.CAS.CASAgeGenderFlags.Human;

        public SimDescription(Household household, Sim actor)
        {
            mHousehold = household;
            mSim = actor;
        }
    }

    public sealed class Household
    {
        public readonly Members mMembers = new Members();

        public static Household ActiveHousehold
        {
            get { return Sim.ActiveActor == null ? null : Sim.ActiveActor.Household; }
        }

        public void Add(SimDescription description)
        {
            mMembers.mAllSimDescriptions.Add(description);
        }

        public sealed class Members
        {
            public readonly List<SimDescription> mAllSimDescriptions = new List<SimDescription>();
        }
    }
}

namespace Sims3.SimIFace.CAS
{
    [Flags]
    public enum CASAgeGenderFlags : uint
    {
        PersonalFlag = 1,
        Human = 0x100,
        OtherSpecies = 0x200,
        LittleDog = 0x500,
        SpeciesMask = 0xcf00,
    }
}

namespace ScriptCore
{
    public sealed class EventQueue
    {
    }

    public class EventQueueInitializer
    {
        static EventQueueInitializer()
        {
            AppDomain.CurrentDomain.SetData("EventQueueCtor", typeof(EventQueue).GetConstructor(Type.EmptyTypes));
        }
    }

    public sealed class Random
    {
        public Random()
        {
            AppDomain.CurrentDomain.SetData("RandomGen", this);
        }
    }

    public sealed class ProfilerUtils
    {
        private ProfilerUtils()
        {
            AppDomain.CurrentDomain.SetData("ProfilerUtils", this);
        }
    }

    public static class ExceptionTrap
    {
        public static Action<object, Exception> OnScriptError;
    }

    public enum ScriptExecuteType
    {
        InitFailed,
        None
    }

    public sealed class ScriptProxy
    {
        public ScriptProxy(PlumbBob target)
        {
            Target = target;
        }

        public PlumbBob Target { get; private set; }
        public ScriptExecuteType ExecuteType { get; private set; }
        public int PostLoads { get; private set; }

        public void Simulate() { }

        public void PostLoad()
        {
            ++PostLoads;
            Target.Publish();
            ExecuteType = ScriptExecuteType.None;
        }
    }
}
