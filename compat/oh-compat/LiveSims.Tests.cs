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
}

namespace Sims3.Gameplay.Autonomy
{
    public enum CommodityKind { Bladder = 6, Hunger = 7, Energy = 8, Hygiene = 9, Fun = 10, Social = 16 }
    public class Motive { protected float mValue; public Motive(float value) { mValue = value; } }
    public class Motives { public Dictionary<int, Motive> mMotives = new Dictionary<int, Motive>(); }
    public class Autonomy { public Motives mMotives = new Motives(); }
    public class InteractionObjectPair { public object mTarget; }
}

namespace Sims3.Gameplay.Interactions
{
    public class InteractionInstance
    {
        public Utilities.DateAndTime InteractionStartedAt;
        public InteractionObjectPair InteractionObjectPair = new InteractionObjectPair();
    }
    public class Eat : InteractionInstance { public class Bite<T> : InteractionInstance { } }
}

namespace Sims3.Gameplay.ObjectComponents
{
    public class RoutingComponent { protected List<object> mRouteActions = new List<object>(); }
    public class SimRouting : RoutingComponent { public List<object> Actions { get { return mRouteActions; } } }
}

namespace Sims3.Gameplay.Core
{
    public class Lot { public ulong mLotId; }
    public class LotManager { public static List<Sim> sActorList = new List<Sim>(); public static Lot sActiveLot; }
}

namespace Sims3.Gameplay.Actors
{
    public class SimDescription { public string mFirstName = "Ann", mLastName = "O\"Hara"; }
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
        public bool mIsSleeping;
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

    private static int Progress(ulong guid, float[] values)
    {
        values[0] = 1.5f;
        values[1] = -2f;
        values[2] = 3f;
        values[3] = follows == 1 ? 7.5f : float.NaN;
        return follows;
    }

    public static int Main()
    {
        VerifyOptIn();
        VerifyLine();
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
        Log.Clear();
        var home = new Lot { mLotId = 0xAE66 };
        var sim = new Sim(0x880F) { mLotCurrent = home, mPosture = new Standing() };
        LotManager.sActiveLot = home;
        LotManager.sActorList.Add(sim);
        object sims = Create();
        Observe(sims, 0);
        Require(Log.Count == 2 && Log[0] == "SIM_HOUR tick=0 sim=000000000000880F name=\"Ann O'Hara\""
            + " lot=000000000000AE66 active=1 pos=1.5,-2,3 interaction=none posture=Actors.Standing asleep=0"
            + " queue=0 head=none route=none hunger=none energy=none bladder=none hygiene=none social=none fun=none",
            "an idle Sim: " + Log[0]);
        Require(Log[1].StartsWith("SIM_HOUR_END tick=0 sims=1 ms="), "the cost: " + Log[1]);

        Log.Clear();
        var eat = new Eat { InteractionStartedAt = { Ticks = 1040 } };
        eat.InteractionObjectPair.mTarget = home;
        sim.mInteractionQueue.mInteractionList.Add(eat);
        sim.mInteractionQueue.mInteractionList.Add(new Eat());
        sim.mAutonomy.mMotives.mMotives[7] = new Motive(-99.5f);
        var routing = new SimRouting();
        routing.Actions.Add(eat);
        sim.mObjComponents = new List<object> { home, routing };
        LotManager.sActiveLot = null;
        Observe(sims, 100);
        Require(Log[0].Contains(" active=0 ") && Log[0].Contains(" interaction=none posture=")
            && Log[0].Contains(" queue=2 head=Interactions.Eat route=waiting hunger=-99.5 energy=none"),
            "a head that has not begun, a route without movement: " + Log[0]);

        Log.Clear();
        sim.mInteractionQueue.mIsHeadInteractionActive = true;
        sim.mInteractionQueue.mRunningInteractions.Push(eat);
        sim.mInteractionQueue.mRunningInteractions.Push(new Eat.Bite<string>());
        follows = 1;
        Observe(sims, 200);
        Require(Log[0].Contains(" interaction=Interactions.Eat for=160 target=Core.Lot"
            + " inner=Interactions.Eat+Bite`1 posture=") && Log[0].Contains(" route=running walked=7.5 "),
            "a running interaction on a route: " + Log[0]);
        follows = 0;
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
        // A broken trace must not end the session.
        LotManager.sActorList[0].mInteractionQueue.mInteractionList[0].InteractionObjectPair = null;
        LotManager.sActorList[0].mInteractionQueue.mInteractionList[0] = null;
        Observe(sims, 100);
        Log.Clear();
        LotManager.sActorList = null;
        Observe(sims, 200);
        Require(Log.Count == 1 && Log[0].StartsWith("SIM_HOUR_END tick=200 sims=0"), "no list, no Sims");
    }

    private static void VerifyCost()
    {
        LotManager.sActorList = new List<Sim>();
        for (int i = 0; i < 600; ++i)
            LotManager.sActorList.Add(new Sim((ulong)i + 1));
        object sims = Create();
        Log.Clear();
        Observe(sims, 0);
        Require(Log.Count == 501 && Log[500].Contains(" sims=600 "), "a bound on the lines: " + Log.Count);
        Console.WriteLine(Log[500]);
    }

    private static void VerifyNative()
    {
        var values = new float[4];
        object answer = trace.GetMethod("Read", BindingFlags.Static | BindingFlags.NonPublic)
            .Invoke(null, new object[] { 7UL, values });
        Require((int)answer == -1 && Array.TrueForAll(values, float.IsNaN), "no saved world, no place");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
