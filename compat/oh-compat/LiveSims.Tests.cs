using System;
using System.Collections.Generic;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.Actors;
using Sims3.Gameplay.Autonomy;
using Sims3.Gameplay.Core;
using Sims3.Gameplay.Interactions;
using Sims3.Gameplay.ObjectComponents;

namespace ScriptCore
{
    public class ScriptProxy { public Sims3.SimIFace.ObjectGuid mObjectId; }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid { public ulong mValue; }
}

namespace Sims3.Gameplay.Utilities
{
    public struct DateAndTime { public long Ticks; }
    public struct AlarmHandle { public uint mId; }
    public class PairedListDictionary<TKey, TValue> { protected List<TKey> mKeys = new List<TKey>(); public void Add(TKey key) { mKeys.Add(key); } }
}

namespace Sims3.Gameplay.Autonomy
{
    public enum CommodityKind { Bladder = 6, Hunger = 7, Energy = 8, Hygiene = 9, Fun = 10, Social = 16 }
    public class Motive { protected float mValue; public bool mInstanceHasDecay = true; public Motive(float value) { mValue = value; } }
    public class Motives { public Dictionary<int, Motive> mMotives = new Dictionary<int, Motive>(); }
    public class SituationComponent { public List<object> mSituations = new List<object>(); }
    public class Autonomy
    {
        public bool mbHighLOD, InAutonomyManagerQueue, AllowedToRunMetaAutonomy = true;
        public float mLastTime;
        public int mAutonomyDisabledCount;
        public Utilities.DateAndTime mTimeInteractionQueueBecameEmpty;
        public SituationComponent mSituationComponent = new SituationComponent();
        public Motives mMotives = new Motives();
    }
    public class InteractionObjectPair { public object mTarget; }
}

namespace Sims3.Gameplay.Interactions
{
    public class InteractionInstance
    {
        public Utilities.DateAndTime InteractionStartedAt;
        public InteractionObjectPair InteractionObjectPair = new InteractionObjectPair();
    }
    public interface ICountsAsWorking { }
    public class RabbitHoleInteraction<T> : InteractionInstance { }
    public class Cinema : RabbitHoleInteraction<string> { }
    public class Work : RabbitHoleInteraction<string>, ICountsAsWorking { }
    public class StandUp : InteractionInstance { }
    public class Eat : InteractionInstance { public class Bite<T> : InteractionInstance { } }
}

namespace Sims3.Gameplay.Situations
{
    public class Party { }
    public class GroupingSituation
    {
        public Sim mLeader;
        public Utilities.PairedListDictionary<Sim, string> mParticipants = new Utilities.PairedListDictionary<Sim, string>();
        public Utilities.AlarmHandle mValidationAlarmHandle;
    }
}

namespace Sims3.Gameplay.ObjectComponents
{
    public class RoutingComponent { protected List<object> mRouteActions = new List<object>(); }
    public class SimRouting : RoutingComponent { public List<object> Actions { get { return mRouteActions; } } }
}

namespace Sims3.Gameplay.Core
{
    public enum MetaAutonomyType { Residential, Pool }
    public class Lot { public ulong mLotId; public MetaAutonomyType mMetaAutonomyType; }
    public class LotManager { public static List<Sim> sActorList = new List<Sim>(); public static Lot sActiveLot; }
}

namespace Sims3.Gameplay.Actors
{
    public class Household { public ulong mLotId; }
    public class Clerk { }
    public class Postman { }
    public class CareerManager { public object mJob; }
    public class MoodManager { public int mMoodValue; }
    [Flags]
    public enum ExitReason { None = 0, Finished = 1, Canceled = 2 }
    public class SimDescription
    {
        public string mFirstName = "Ann", mLastName = "O\"Hara";
        public Household mHousehold;
        public CareerManager CareerManager = new CareerManager();
        public Clerk AssignedRole;
        public Postman Service;
    }
    public class InteractionQueue
    {
        public List<InteractionInstance> mInteractionList = new List<InteractionInstance>();
        public Stack<InteractionInstance> mRunningInteractions = new Stack<InteractionInstance>();
        public bool mIsHeadInteractionActive;
    }
    public class Standing { }
    public class GameObject
    {
        protected ScriptCore.ScriptProxy mParent;
        public Lot mLotCurrent;
        public List<object> mObjComponents;
        public GameObject(ulong id)
        {
            mParent = id == 0 ? null : new ScriptCore.ScriptProxy { mObjectId = { mValue = id } };
        }
        // The trace must not run the game's code.
        public ulong ObjectId { get { throw new InvalidOperationException("a script getter ran"); } }
    }
    public class Sim : GameObject
    {
        public SimDescription mSimDescription = new SimDescription();
        public object mPosture;
        public bool mIsSleeping, mLastInteractionSucceeded, mLastInteractionWasAutonomous, WasHiddenForLowAutonomy;
        protected ExitReason mExitReason;
        public ExitReason Leave { set { mExitReason = value; } }
        public MoodManager mMoodManager = new MoodManager();
        public InteractionQueue mInteractionQueue = new InteractionQueue();
        public Autonomy.Autonomy mAutonomy = new Autonomy.Autonomy();
        public Sim(ulong id) : base(id) { }
    }
}

public static class LiveSimsTests
{
    private const long Hour = 100;
    private static readonly List<string> Log = new List<string>();
    private static readonly Type trace = typeof(ManagedTaskBridge).Assembly.GetType("OpenHood.Compat.LiveSims", true);
    private static int follows;
    private static float refused;
    private static ulong carriedBy, odd;

    private static int Progress(ulong guid, float[] values, out ulong carrier)
    {
        carrier = carriedBy;
        if (guid == odd)
            throw new InvalidOperationException("odd");
        values[0] = 1.5f;
        values[1] = -2f;
        values[2] = 3f;
        values[3] = follows > 0 ? 7.5f : float.NaN;
        values[4] = refused;
        values[5] = 0.004f;
        values[6] = 1f;
        values[7] = float.NaN;
        values[8] = 0f;
        return follows;
    }

    public static int Main()
    {
        VerifyOptIn();
        VerifyLine();
        VerifyReasons();
        VerifyHours();
        VerifyFailure();
        VerifyCost();
        VerifyNative();
        Console.WriteLine("Live Sim trace check passed.");
        return 0;
    }

    private static object Create()
    {
        var progress = Delegate.CreateDelegate(trace.GetNestedType("Progress", BindingFlags.NonPublic),
            typeof(LiveSimsTests).GetMethod("Progress", BindingFlags.Static | BindingFlags.NonPublic));
        return Activator.CreateInstance(trace, BindingFlags.Instance | BindingFlags.NonPublic, null,
            new object[] { typeof(LiveSimsTests).Assembly, Hour, progress, new Action<string>(Log.Add) }, null);
    }

    private static void Observe(object sims, long elapsed)
    {
        trace.GetMethod("Observe", BindingFlags.Instance | BindingFlags.NonPublic)
            .Invoke(sims, new object[] { elapsed, elapsed + 1000 });
    }

    private static void VerifyOptIn()
    {
        var create = trace.GetMethod("Create", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (string value in new[] { null, "", "0", "yes", "1" })
        {
            Log.Clear();
            Environment.SetEnvironmentVariable("OPENHOOD_LIVE_SIMS", value);
            object made = create.Invoke(null,
                new object[] { typeof(LiveSimsTests).Assembly, Hour, new Action<string>(Log.Add) });
            Require((made != null) == (value == "1") && Log.Count == (value == "yes" ? 1 : 0), "opt-in: " + value);
        }
        Environment.SetEnvironmentVariable("OPENHOOD_LIVE_SIMS", null);
    }

    private static void VerifyLine()
    {
        long hour = 400;
        Log.Clear();
        var home = new Lot { mLotId = 0xAE66 };
        var sim = new Sim(0x880F) { mLotCurrent = home, mPosture = new Standing() };
        LotManager.sActiveLot = home;
        LotManager.sActorList.Add(sim);
        object sims = Create();
        Observe(sims, 0);
        Require(Log.Count == 2 && Log[0] == "SIM_HOUR tick=0 sim=000000000000880F name=\"Ann O'Hara\""
            + " lot=000000000000AE66 home=none active=1 pos=1.5,-2,3 refused=0 interaction=none posture=Actors.Standing asleep=0"
            + " queue=0 head=none route=none lod=low updated=none hunger=none energy=none bladder=none hygiene=none social=none fun=none held=none"
            + " venue=Residential with=none meta=1 disabled=0 inturn=0 emptyfor=none last=none lastseen=none begun=0 lastok=0 lastauto=0"
            + " exit=None mood=0 job=none role=none service=none hidden=0 opacity=0.004 shown=1 room=none outside=0",
            "an idle Sim: " + Log[0]);
        Require(Log[1].StartsWith("SIM_HOUR_END tick=0 hour=10 sims=1 cut=0 failed=0 ms="), "the cost: " + Log[1]);

        Log.Clear();
        var eat = new Eat { InteractionStartedAt = { Ticks = 1040 } };
        eat.InteractionObjectPair.mTarget = home;
        sim.mInteractionQueue.mInteractionList.Add(eat);
        sim.mInteractionQueue.mInteractionList.Add(new Eat());
        sim.mAutonomy.mLastTime = 600; // tick 1000
        sim.mAutonomy.mMotives.mMotives[7] = new Motive(-99.5f);
        var routing = new SimRouting();
        routing.Actions.Add(eat);
        sim.mObjComponents = new List<object> { home, routing };
        LotManager.sActiveLot = null;
        Observe(sims, 100);
        Require(Log[0].Contains(" active=0 ") && Log[0].Contains(" interaction=none posture=")
            && Log[0].Contains(" queue=2 head=Interactions.Eat route=waiting lod=low updated=100 hunger=-99.5 energy=none"),
            "a head that has not begun, a route without movement: " + Log[0]);

        Log.Clear();
        // The game stands the Sim up before the head of the queue begins.
        sim.mInteractionQueue.mRunningInteractions.Push(new StandUp { InteractionStartedAt = { Ticks = 1010 } });
        Observe(sims, 150);
        Require(Log.Count == 0, "still the same hour");
        Observe(Create(), 150);
        Require(Log[0].Contains(" interaction=none inner=Interactions.StandUp innerfor=140 posture=")
            && Log[0].Contains(" head=Interactions.Eat "), "a change of posture is named: " + Log[0]);
        sim.mInteractionQueue.mRunningInteractions.Clear();

        Log.Clear();
        sim.mAutonomy.mbHighLOD = true;
        sim.mInteractionQueue.mIsHeadInteractionActive = true;
        sim.mInteractionQueue.mRunningInteractions.Push(eat);
        sim.mInteractionQueue.mRunningInteractions.Push(new Eat.Bite<string>());
        follows = 1;
        Observe(sims, 200);
        Require(Log[0].Contains(" interaction=Interactions.Eat for=160 target=Core.Lot kind=other"
            + " inner=Interactions.Eat+Bite`1 innerfor=none posture=") && Log[0].Contains(" route=running walked=7.5 lod=high updated=200 "),
            "a running interaction on a route: " + Log[0]);

        Log.Clear();
        follows = 2;
        carriedBy = 0xCA;
        sim.mInteractionQueue.mInteractionList[0] = new Work();
        Observe(sims, 300);
        Require(Log[0].Contains(" kind=work ") && Log[0].Contains(
            " route=waiting carrier=00000000000000CA carrierroute=running walked=7.5 lod="), "a Sim in a car: " + Log[0]);
        Log.Clear();
        follows = 0;
        sim.mInteractionQueue.mInteractionList[0] = new Cinema();
        Observe(sims, 400);
        Require(Log[0].Contains(" kind=rabbithole ") && Log[0].Contains(
            " carrier=00000000000000CA carrierroute=none lod="), "a Sim on a parked object: " + Log[0]);
        carriedBy = 0;
        sim.mInteractionQueue.mInteractionList[0] = eat;

        // The world counts for the whole session, the line names the hour.
        sim.mSimDescription.mHousehold = new Household { mLotId = 0xAE66 };
        foreach (var step in new[] { new[] { 5f, 5f }, new[] { 7f, 2f }, new[] { 7f, 0f }, new[] { 1f, 1f } })
        {
            Log.Clear();
            refused = step[0];
            Observe(sims, hour += 100);
            Require(Log[0].Contains(" home=1 active=0 ") && Log[0].Contains(" refused=" + step[1] + " interaction="),
                "plans refused at home: " + Log[0]);
        }
        refused = 0;
        sim.mSimDescription.mHousehold.mLotId = 0xAE67;
        Log.Clear();
        Observe(sims, hour += 100);
        Require(Log[0].Contains(" home=0 "), "away from home: " + Log[0]);
        sim.mSimDescription.mHousehold.mLotId = 0;
        Log.Clear();
        Observe(sims, hour + 100);
        Require(Log[0].Contains(" home=none "), "a household without a home: " + Log[0]);
    }

    // Why a Sim that could choose something stands still.
    private static void VerifyReasons()
    {
        var saved = LotManager.sActorList;
        var pool = new Lot { mLotId = 5, mMetaAutonomyType = MetaAutonomyType.Pool };
        var sim = new Sim(0x11) { mLotCurrent = pool, mLastInteractionSucceeded = true, WasHiddenForLowAutonomy = true, Leave = ExitReason.Finished | ExitReason.Canceled };
        LotManager.sActorList = new List<Sim> { sim };
        object sims = Create();
        var eat = new Eat { InteractionStartedAt = { Ticks = 1010 } };
        sim.mInteractionQueue.mInteractionList.Add(eat);
        sim.mInteractionQueue.mInteractionList.Add(new Eat());
        sim.mInteractionQueue.mIsHeadInteractionActive = true;
        Observe(sims, 20);
        Observe(sims, 30);
        sim.mInteractionQueue.mInteractionList[0] = new Work { InteractionStartedAt = { Ticks = 1040 } };
        Observe(sims, 40);
        sim.mInteractionQueue.mInteractionList.Clear();
        sim.mInteractionQueue.mIsHeadInteractionActive = false;
        sim.mAutonomy.mTimeInteractionQueueBecameEmpty.Ticks = 1041;
        sim.mAutonomy.mAutonomyDisabledCount = 2;
        sim.mAutonomy.AllowedToRunMetaAutonomy = false;
        sim.mAutonomy.InAutonomyManagerQueue = true;
        sim.mAutonomy.mMotives.mMotives[7] = new Motive(80);
        sim.mAutonomy.mMotives.mMotives[8] = new Motive(80) { mInstanceHasDecay = false };
        sim.mAutonomy.mMotives.mMotives[6] = new Motive(80) { mInstanceHasDecay = false };
        var group = new Sims3.Gameplay.Situations.GroupingSituation { mLeader = sim, mValidationAlarmHandle = new Sims3.Gameplay.Utilities.AlarmHandle { mId = 3 } };
        group.mParticipants.Add(sim);
        group.mParticipants.Add(new Sim(0x12));
        sim.mAutonomy.mSituationComponent.mSituations.AddRange(new object[] { null, group, new Sims3.Gameplay.Situations.Party() });
        sim.mMoodManager.mMoodValue = -31;
        sim.mSimDescription.CareerManager.mJob = new Work();
        sim.mSimDescription.AssignedRole = new Clerk();
        sim.mSimDescription.Service = new Postman();
        Log.Clear();
        Observe(sims, 100);
        Require(Log[0].EndsWith(" held=energy|bladder venue=Pool"
            + " with=Situations.GroupingSituation(leader=0000000000000011,members=2,check=1)|Situations.Party"
            + " meta=0 disabled=2 inturn=1 emptyfor=59 last=Interactions.Work lastseen=60 begun=1 lastok=1 lastauto=0"
            + " exit=Finished|Canceled mood=-31 job=Interactions.Work role=Actors.Clerk service=Actors.Postman hidden=1 opacity=0.004 shown=1 room=none outside=0"),
            "why a Sim stands: " + Log[0]);
        group.mLeader = null;
        group.mParticipants = null;
        group.mValidationAlarmHandle = new Sims3.Gameplay.Utilities.AlarmHandle();
        Log.Clear();
        Observe(sims, 200);
        Require(Log[0].Contains(" with=Situations.GroupingSituation(leader=none,members=0,check=0)|")
            && Log[0].Contains(" last=Interactions.Work lastseen=160 begun=0 "), "a group without a check: " + Log[0]);
        LotManager.sActorList = saved;
    }

    private static void VerifyHours()
    {
        Log.Clear();
        object sims = Create();
        foreach (long tick in new long[] { 5, 10, 99, 101, 150, 199, 350 })
            Observe(sims, tick);
        Require(Log.FindAll(line => line.StartsWith("SIM_HOUR ")).Count == 3, "one line for each hour begun");
    }

    private static void VerifyFailure()
    {
        Log.Clear();
        LotManager.sActorList.Add(new Sim(0) { mInteractionQueue = null, mAutonomy = null, mSimDescription = null });
        LotManager.sActorList.Add(null);
        object sims = Create();
        Observe(sims, 0);
        Require(Log.Count == 3 && Log[1].Contains("sim=0000000000000000 name=\"\" lot=none"),
            "a Sim that is being taken apart keeps its line");
        // One odd Sim leaves the others their lines, and few lines of its own.
        odd = 0x880F;
        for (int hour = 1; hour < 9; ++hour)
        {
            Log.Clear();
            Observe(sims, hour * 100);
            Require(Log.FindAll(line => line.StartsWith("SIM_HOUR ")).Count == 1
                && Log.FindAll(line => line.StartsWith("SIM_HOUR_FAIL ")).Count == (hour < 6 ? 1 : 0)
                && Log[Log.Count - 1].Contains(" failed=1 "), "hour " + hour + ": " + string.Join(";", Log));
        }
        Log.Clear();
        LotManager.sActorList = null;
        Observe(sims, 900);
        Require(Log.Count == 1 && Log[0].StartsWith("SIM_HOUR_END tick=900 hour=19 sims=0"), "no list, no Sims");
    }

    private static void VerifyCost()
    {
        LotManager.sActorList = new List<Sim>();
        for (int i = 0; i < 600; ++i)
            LotManager.sActorList.Add(new Sim((ulong)i + 1));
        object sims = Create();
        Log.Clear();
        Observe(sims, 0);
        Require(Log.Count == 501 && Log[500].Contains(" sims=600 cut=100 "), "a bound on the lines: " + Log.Count);
        Console.WriteLine(Log[500]);
        foreach (Sim sim in LotManager.sActorList)
        {
            sim.mInteractionQueue.mInteractionList.Add(new Eat());
            sim.mInteractionQueue.mIsHeadInteractionActive = true;
        }
        var watch = System.Diagnostics.Stopwatch.StartNew();
        for (int tick = 1; tick < 100; ++tick)
            Observe(sims, tick);
        Console.WriteLine("99 looks at 500 Sims: " + watch.Elapsed.TotalMilliseconds.ToString("0.0") + " ms");
    }

    private static void VerifyNative()
    {
        var values = new float[9];
        object answer = trace.GetMethod("Read", BindingFlags.Static | BindingFlags.NonPublic)
            .Invoke(null, new object[] { 7UL, values, 0UL });
        Require((int)answer == -1 && Array.TrueForAll(values, float.IsNaN), "no saved world, no place");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
