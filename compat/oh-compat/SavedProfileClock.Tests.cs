using System;
using System.Collections.Generic;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.CAS;
using Sims3.Gameplay.Utilities;
using Gameflow = Sims3.Gameplay.Gameflow;
using Speed = Sims3.SimIFace.Gameflow.GameSpeed;

public static class SavedProfileClockTests
{
    public static int Main(string[] arguments)
    {
        if (arguments.Length == 1)
        {
            VerifyInstalledDeathMembers(arguments[0]);
            return 0;
        }
        var sample = typeof(ManagedTaskBridge).GetMethod("SecondsOfDay",
            BindingFlags.NonPublic | BindingFlags.Static);
        var at = (Func<long, float>)Delegate.CreateDelegate(typeof(Func<long, float>), sample);
        Require(at(54000L * 1000000 + 1) == 1.6f, "old calendar retains single-tick precision");
        Require(at(54000) == 0 && at(2250) == 3600, "midnight and one hour");
        Require(at(-1) == -1.6f, "signed native remainder");

        var bind = typeof(ManagedTaskBridge).GetMethod("BindCalendar", BindingFlags.NonPublic | BindingFlags.Static);
        var sampleCalendar = (Func<float?>)bind.Invoke(null, new object[] { typeof(SimClock) });
        Require(sampleCalendar() == null, "early frames have no calendar singleton");
        SimClockUtils.Activate();
        SimClock.StartTicks = 53900;
        SimClock.Counter = 25;
        SimClock.TicksAdvanced = 76;
        Require(sampleCalendar() == 1.6f, "frame samples all three managed clock components");

        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileClock", true);
        var begin = type.GetMethod("Begin", BindingFlags.Static | BindingFlags.NonPublic);
        var observe = type.GetMethod("ObserveElapsedTicks", BindingFlags.Instance | BindingFlags.NonPublic);
        var target = type.GetProperty("TargetTicks", BindingFlags.Instance | BindingFlags.NonPublic);
        var saved = new Household();
        bool ready = false;
        object[] args = { typeof(SavedProfileClockTests).Assembly, saved, new Func<bool>(() => ready) };

        Household.ActiveHousehold = saved;
        Rejects(() => begin.Invoke(null, args));
        ready = true;
        Household.ActiveHousehold = new Household();
        Rejects(() => begin.Invoke(null, args));
        Household.ActiveHousehold = saved;

        SimClock.StartTicks = 53000;
        SimClock.Counter = 124;
        SimClock.TicksAdvanced = 1000;
        object window = begin.Invoke(null, args);
        Require((long)target.GetValue(window, null) == 112500, "50 hours use the installed units");
        Require(Read(observe, window) == 0, "an unchanged paused clock contributes zero ticks");
        SimClock.Counter += 2250;
        Require(Read(observe, window) == 2250, "the saved offset does not count as elapsed time");
        SimClock.Counter += 110249;
        Require(Read(observe, window) == 112499, "the tick before the target is still below 50 hours");
        SimClock.Counter += 1;
        Require(Read(observe, window) == 112500, "the clock delta reaches 50 hours exactly");
        SimClock.Counter++;
        Require(Read(observe, window) == 112501, "report measured overshoot without rounding");

        window = begin.Invoke(null, args);
        SimClock.Counter--;
        Rejects(() => observe.Invoke(window, null));
        SimClock.Counter++;
        Rejects(() => observe.Invoke(window, null));

        window = begin.Invoke(null, args);
        SimClock.TicksAdvanced += 112500;
        Rejects(() => observe.Invoke(window, null));
        window = begin.Invoke(null, args);
        SimClock.StartTicks += 112500;
        Rejects(() => observe.Invoke(window, null));

        window = begin.Invoke(null, args);
        Household.ActiveHousehold = new Household();
        Rejects(() => observe.Invoke(window, null));
        Household.ActiveHousehold = saved;
        window = begin.Invoke(null, args);
        ready = false;
        Rejects(() => observe.Invoke(window, null));
        VerifyWorkload(saved);
        VerifySelection();
        VerifyLiveDeath();
        return 0;
    }

    private static void VerifySelection()
    {
        var workload = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileWorkload", true);
        var bind = workload.GetMethod("BindSelection", BindingFlags.Static | BindingFlags.NonPublic);
        var read = (Func<long>)bind.Invoke(null, new object[] { typeof(SavedProfileClockTests).Assembly });
        Require(read() == 0, "there is no default actor to focus");
        const ulong first = 0xf000000000000021;
        var selected = new Sims3.Gameplay.Actors.Sim(first);
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = selected;
        Require(unchecked((ulong)read()) == first && ReferenceEquals(selected, Sims3.Gameplay.Core.PlumbBob.SelectedActor),
            "read the full object ID without replacing the selection");
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = new Sims3.Gameplay.Actors.Sim(0x21);
        Require(read() == 0x21, "follow a new selection even when low bits coincide");
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = null;
        Require(read() == 0, "forget a vanished selection");
    }

    // Every member the death trace and its calls find by name, in the game's own
    // assemblies. The argument is the folder with the extracted script DLLs.
    private static void VerifyInstalledDeathMembers(string directory)
    {
        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveDeath", true);
        var load = new Func<string, Assembly>(name =>
            Assembly.LoadFrom(System.IO.Path.Combine(directory, name + ".dll")));
        load("ScriptCore");
        var simInterface = load("SimIFace");
        load("UI");
        load("Sims3GameplayObjects");
        var gameplay = load("Sims3GameplaySystems");
        const BindingFlags any = BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
        const string sim = "Sims3.Gameplay.Actors.Sim";
        const string queue = "Sims3.Gameplay.ActorSystems.InteractionQueue";
        const string interaction = "Sims3.Gameplay.Interactions.InteractionInstance";
        const string change = "Sims3.Gameplay.ActorSystems.SimTemperature+GetSkinColorChange";
        const string description = "Sims3.Gameplay.CAS.SimDescription";
        const string situations = "Sims3.Gameplay.Services.";
        var member = type.GetMethod("Member", any);
        foreach (string name in new[]
        {
            sim + "/Position", sim + "/mPendingOutfitInfo", sim + "/mVisibleOutfitInfo",
            sim + "/mActiveSwitchOutfitHelper", sim + "+OutfitInfo/Category", sim + "/BuffManager",
            sim + "/Motives", sim + "/InteractionQueue", sim + "/ExitReason", sim + "/SynchronizationLevel",
            sim + "/SynchronizationRole", sim + "/SynchronizationTarget", sim + "/Interactions",
            queue + "/InteractionList", queue + "/mIsHeadInteractionLocked", queue + "/RunningInteraction",
            queue + "/TransitionInteraction", interaction + "/Cancelled", interaction + "/MustRun",
            interaction + "/InteractionDefinition", change + "/InteractionDefinition", change + "+Definition/BuffToAdd",
            "Sims3.Gameplay.Interactions.InteractionPriority/Level",
            "Sims3.Gameplay.Interactions.InteractionPriority/Value",
            "Sims3.Gameplay.Autonomy.InteractionObjectPair/InteractionDefinition",
            sim + "/ObjectId", sim + "/SimDescription", sim + "/InWorld", sim + "/IsNPC", sim + "/LotCurrent",
            sim + "/OccultManager", sim + "/CurrentInteraction", "Sims3.Gameplay.Core.Lot/IsWorldLot",
            "Sims3.Gameplay.Core.Lot/IsDivingLot", description + "/FullName", description + "/DeathStyle",
            description + "/IsDead", description + "/IsPregnant", description + "/IsGhost",
            description + "/AssignedRole", description + "/CanBeKilledOnJob", description + "/CreatedSim",
            "Sims3.Gameplay.CAS.Household/AllActors", "Sims3.Gameplay.Services.GrimReaper/Pool",
            situations + "ServiceSituation/Child", situations + "GrimReaperSituation+ReapSoul/Target",
            situations + "GrimReaperSituation+ReapSoul/mDeathProgress", "Sims3.Gameplay.Objects.Urnstone/ObjectId",
            "Sims3.Gameplay.Objects.Urnstone/DeadSimsDescription",
            "Sims3.Gameplay.ActorSystems.OccultImaginaryFriend/IsReal"
        })
        {
            var parts = name.Split('/');
            Require(member.Invoke(null, new object[] { gameplay.GetType(parts[0], true), parts[1] }) != null, name);
        }
        var named = type.GetMethod("NamedMethod", any);
        foreach (string name in new[]
        {
            sim + "/FlagIsSet/CurrentOutfitCanHaveSuntan",
            "Sims3.Gameplay.ActorSystems.BuffManager/HasElement/Suntanned",
            "Sims3.Gameplay.Autonomy.Motives/GetValue/Temperature"
        })
        {
            var parts = name.Split('/');
            object method = named.Invoke(null, new object[] { gameplay.GetType(parts[0], true), parts[1], parts[2] });
            Require(method != null, name);
        }
        var clock = gameplay.GetType("Sims3.Gameplay.Utilities.SimClock", true);
        var seasons = gameplay.GetType("Sims3.Gameplay.Seasons.SeasonsManager", true);
        Require(gameplay.GetType(interaction, true).GetMethod("GetPriority", Type.EmptyTypes) != null
            && clock.GetProperty("HoursPassedOfDay", any) != null && clock.GetMethod("IsNightTime", Type.EmptyTypes) != null
            && seasons.GetProperty("DEBUG_EnabledNoInstantiate", any) != null
            && seasons.GetProperty("Temperature", any) != null, "the inputs of the sun line");
        var position = simInterface.GetType("Sims3.SimIFace.Vector3", true);
        Require(position.GetField("x") != null && position.GetField("y") != null && position.GetField("z") != null,
            "the position");
        VerifyInstalledCalls(type, gameplay, simInterface, position);
        Console.WriteLine("verified the members of the death trace in the installed assemblies");
    }

    // The calls themselves and the types behind the refusals.
    private static void VerifyInstalledCalls(Type type, Assembly gameplay, Assembly simInterface, Type position)
    {
        const BindingFlags any = BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
        var method = type.GetMethod("Method", any);
        foreach (string name in new[]
        {
            "ActorSystems.OccultManager/HasOccultType", "ActorSystems.OccultImaginaryFriend/TryGetOccultFromSim",
            "Situations.HolographicProjectionSituation/IsSimHolographicallyProjected",
            "Services.ServiceSituation/IsSimOnJob", "Services.ServiceSituation/FindServiceSituationInvolving"
        })
        {
            var parts = name.Split('/');
            object[] arguments = { gameplay.GetType("Sims3.Gameplay." + parts[0], true), parts[1] };
            Require(method.Invoke(null, arguments) != null, name);
        }
        gameplay.GetType("Sims3.Gameplay.Roles.NPCAnimal", true);
        gameplay.GetType("Sims3.Gameplay.Services.GrimReaperSituation", true);
        var sim = gameplay.GetType("Sims3.Gameplay.Actors.Sim", true);
        var death = gameplay.GetType("Sims3.Gameplay.CAS.SimDescription", true).GetNestedType("DeathType");
        var urnstone = gameplay.GetType("Sims3.Gameplay.Objects.Urnstone", true);
        var killSim = urnstone.GetNestedType("KillSim", any);
        Require(sim.GetMethod("CanBeKilled", Type.EmptyTypes) != null && Enum.IsDefined(death, "Meteor")
            && sim.GetMethod("Kill", new[] { death }) != null, "Sim.Kill");
        Require(killSim.GetField("Singleton", BindingFlags.Static | any) != null, "KillSim.Singleton");
        Require(gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true).GetProperty("SelectedActor", any) != null
            && gameplay.GetType("Sims3.Gameplay.Services.GrimReaper", true).GetProperty("Instance", any) != null
            && gameplay.GetType("Sims3.Gameplay.Objects.Miscellaneous.Meteor", true)
                .GetMethod("TriggerMeteorEvent", new[] { position }) != null, "the meteor and the reaper");
        Require(simInterface.GetType("Sims3.SimIFace.Queries", true).GetMethod("GetObjects", new[] { typeof(Type) }) != null
            && simInterface.GetType("Sims3.SimIFace.Simulator", true).GetMethod("AddObject", new[] { typeof(object) }) != null
            && gameplay.GetType("Sims3.Gameplay.OneShotFunctionTask", true)
                .GetConstructor(new[] { gameplay.GetType("Sims3.Gameplay.Function", true) }) != null, "the task and the count");
        Require(simInterface.GetType("Sims3.SimIFace.ObjectGuid", true).GetField("mValue", any) != null, "the object id");
    }

    private static void VerifyLiveDeath()
    {
        var fixture = typeof(SavedProfileClockTests).Assembly;
        var type = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveDeath", true);
        var observe = type.GetMethod("Observe", BindingFlags.Instance | BindingFlags.NonPublic);
        var stop = type.GetMethod("Stop", BindingFlags.Instance | BindingFlags.NonPublic);
        var shelter = type.GetField("Shelter", BindingFlags.Static | BindingFlags.NonPublic);
        shelter.SetValue(null, new Func<float, float, float, int>((x, y, z) => x == 0x31 ? 6 : 0));
        var log = new List<string>();
        Func<Household, bool, object> request = (household, direct) => Activator.CreateInstance(type,
            BindingFlags.Instance | BindingFlags.NonPublic, null, new object[]
            {
                fixture, fixture, fixture, household, 10, direct, 37L, new Action<string>(log.Add)
            }, null);
        Func<string, bool> logged = text => log.Exists(line =>
            line.StartsWith("OPENHOOD_LIVE_METEOR: ") && line.Contains(text));

        // The meteor falls once, at the selected Sim, from a task of the game.
        var walker = new Sims3.Gameplay.Actors.Sim(0x31);
        var parent = new Sims3.Gameplay.Actors.Sim(0x32);
        parent.SimDescription.IsPregnant = true;
        var home = new Household();
        home.AllActors.AddRange(new[] { parent, walker });
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = walker;
        object meteor = request(home, false);
        observe.Invoke(meteor, new object[] { 369L });
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 0 && log.Count == 1, "nothing happens before the minute");
        observe.Invoke(meteor, new object[] { 370L });
        observe.Invoke(meteor, new object[] { 371L });
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 1, "one task for one request");
        Require(Sims3.Gameplay.Objects.Miscellaneous.Meteor.Strikes.Count == 0, "no game call outside a script task");
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Sims3.Gameplay.Objects.Miscellaneous.Meteor.Strikes.Count == 1
            && Sims3.Gameplay.Objects.Miscellaneous.Meteor.Strikes[0].x == 0x31, "strike the selected Sim");
        Require(logged("Sim 32 0x0000000000000032 cannot be killed: pregnant")
            && logged("Sim 31 0x0000000000000031 can be killed"), "report the household once it is watched");
        Require(log.FindAll(line => line.Contains(" sun: hour 14.5")).Count == 2, "the inputs at the start");

        // Changes only: the Sim walks to the street, KillSim is queued, the Sim is gone.
        log.Clear();
        observe.Invoke(meteor, new object[] { 372L });
        Require(log.Count == 0, "an unchanged household is not logged again");
        walker.LotCurrent.IsWorldLot = true;
        observe.Invoke(meteor, new object[] { 373L });
        Require(log.Count == 1 && logged("cannot be killed: on the world lot"), "name the lot");
        walker.LotCurrent.IsWorldLot = false;
        walker.InWorld = false;
        observe.Invoke(meteor, new object[] { 373L });
        Require(logged("can be killed, death style None, taken out of the world"),
            "a strike that stops before Kill leaves its victim invisible");
        walker.InWorld = true;
        walker.InteractionQueue.Killing = true;
        observe.Invoke(meteor, new object[] { 374L });
        Require(logged("cannot be killed: KillSim is already queued"), "an accepted Kill is visible");

        // The scene is named by its actors' interactions, once per change.
        log.Clear();
        var reaper = new Sims3.Gameplay.Actors.Sim(0x33);
        reaper.SimDescription.CreatedSim = reaper;
        Sims3.Gameplay.Services.GrimReaper.Instance = new Sims3.Gameplay.Services.GrimReaper();
        Sims3.Gameplay.Services.GrimReaper.Instance.Pool.AddRange(
            new[] { reaper.SimDescription, parent.SimDescription });
        Sims3.Gameplay.Services.ServiceSituation.Current =
            new Sims3.Gameplay.Services.Situation { Child = new Household() };
        walker.SimDescription.IsDead = true;
        walker.CurrentInteraction = new Sims3.Gameplay.Objects.Urnstone.KillSim();
        observe.Invoke(meteor, new object[] { 375L });
        observe.Invoke(meteor, new object[] { 376L });
        Require(log.Count == 3 && logged("the reaper 0x0000000000000033: situation " + typeof(Household).FullName
            + ", runs nothing, Sim 31 0x0000000000000031 runs Sims3.Gameplay.Objects.Urnstone+KillSim"),
            "name the step the death is in");
        VerifyDeathScene(walker, reaper, meteor, () => observe.Invoke(meteor, new object[] { 376L }), log);
        log.Clear();
        var reaping = new Sims3.Gameplay.Services.GrimReaperSituation.ReapSoul { Target = walker };
        reaper.CurrentInteraction = reaping;
        observe.Invoke(meteor, new object[] { 377L });
        Require(log.Count == 1 && logged("runs " + reaping.GetType().FullName
            + " of Sim 31 0x0000000000000031 (NormalStarted)"), "name whose soul is reaped");
        // The second reaping of a victim that is already gone.
        reaping.Target = new Sims3.Gameplay.Actors.Sim(0x31) { SimDescription = null };
        observe.Invoke(meteor, new object[] { 378L });
        Require(log.Count == 2 && logged(" of a removed Sim 0x0000000000000031"), "survive a removed target");
        Sims3.Gameplay.Services.GrimReaper.Instance = null;
        home.AllActors.Remove(walker);
        var urnstones = Sims3.SimIFace.Queries.Urnstones;
        urnstones.Add(new Sims3.Gameplay.Objects.Urnstone(0x41) { DeadSimsDescription = walker.SimDescription });
        observe.Invoke(meteor, new object[] { 450L });
        Require(logged("Sim 31 0x0000000000000031 left") && logged("urnstones in the world: 1")
            && logged("a new urnstone 0x0000000000000041 of Sim 31"), "report the end of the death");
        log.Clear();
        urnstones.Add(new Sims3.Gameplay.Objects.Urnstone(0x42));
        observe.Invoke(meteor, new object[] { 500L });
        Require(log.Count == 2 && logged("urnstones in the world: 2")
            && logged("a new urnstone 0x0000000000000042 of nobody"), "report only the new urnstone");

        // Script errors reach the log while the request lives.
        log.Clear();
        ScriptCore.ExceptionTrap.OnScriptError(new ScriptCore.ScriptProxy { Target = walker },
            new InvalidOperationException("no\r\ngraph"));
        Require(log.Count == 1 && logged("script error in Sims3.Gameplay.Actors.Sim")
            && logged("no | graph"), "one line for one script error");
        log.Clear();
        ScriptCore.ExceptionTrap.OnScriptError(new ScriptCore.ScriptProxy { Broken = true },
            new InvalidOperationException("lost"));
        Require(log.Count == 1 && logged("script error in unreadable (") && logged("lost"),
            "an unreadable proxy never disturbs the trap");
        stop.Invoke(meteor, null);
        Require(ScriptCore.ExceptionTrap.OnScriptError == null, "remove only the own listener");

        // The direct request passes over a Sim the game protects.
        log.Clear();
        Sims3.Gameplay.Core.PlumbBob.SelectedActor = parent;
        walker.InteractionQueue.Killing = false;
        home.AllActors.Add(walker);
        object kill = request(home, true);
        observe.Invoke(kill, new object[] { 370L });
        Sims3.SimIFace.Simulator.RunTasks();
        Require(walker.Deaths == 1 && parent.Deaths == 0, "kill the Sim that can be killed");
        Require(logged("Sim 32 0x0000000000000032 cannot be killed: pregnant")
            && logged("Sim.Kill(Meteor) returned True"), "name the refusal and the answer");
        stop.Invoke(kill, null);

        log.Clear();
        walker.LotCurrent.IsWorldLot = true;
        kill = request(home, true);
        observe.Invoke(kill, new object[] { 370L });
        Sims3.SimIFace.Simulator.RunTasks();
        Require(walker.Deaths == 1 && logged("no Sim of the household can be killed"), "never force a death");
        stop.Invoke(kill, null);

        VerifyRefusals(request);

        // A game without its task type loses the request, not the session.
        log.Clear();
        object foreign = Activator.CreateInstance(type, BindingFlags.Instance | BindingFlags.NonPublic, null, new object[]
        {
            typeof(object).Assembly, fixture, fixture, home, 10, true, 37L, new Action<string>(log.Add)
        }, null);
        observe.Invoke(foreign, new object[] { 370L });
        observe.Invoke(foreign, new object[] { 371L });
        Require(log.Count == 2 && logged("the trace ends: "), string.Join("\n", log.ToArray()));
        stop.Invoke(foreign, null);
    }

    // The two Sims of a death wait for each other: say on what each one waits.
    private static void VerifyDeathScene(Sims3.Gameplay.Actors.Sim victim, Sims3.Gameplay.Actors.Sim reaper,
        object request, Action observe, List<string> log)
    {
        const string start = "OPENHOOD_LIVE_METEOR: Sim 31 0x0000000000000031 scene: ";
        Func<string, string> scene = change =>
        {
            log.Clear();
            observe();
            observe();
            Require(log.Count == 1 && log[0].StartsWith(start), "one line for " + change);
            return log[0].Substring(start.Length);
        };
        var kill = new Sims3.Gameplay.Objects.Urnstone.KillSim();
        var queue = victim.InteractionQueue;
        queue.InteractionList.Add(kill);
        queue.RunningInteraction = kill;
        Require(scene("a queued KillSim") == "queue [KillSim MaxDeath/0], head unlocked, runs KillSim, moves to nothing, "
            + "exit reasons None, sync Completed None with nobody, KillSim before its death animation",
            "name the whole state");
        victim.Interactions.Add(new Sims3.Gameplay.Autonomy.InteractionObjectPair(
            new Sims3.Gameplay.Actors.Sim.DeathReaction.Definition()));
        Require(scene("the animation").EndsWith("KillSim in its death animation"), "the animation");
        victim.Interactions.Add(new Sims3.Gameplay.Autonomy.InteractionObjectPair(
            new Sims3.Gameplay.Services.GrimReaperSituation.ReapSoul.Definition()));
        Require(scene("the loop").EndsWith("KillSim in its loop"), "the loop");
        queue.InteractionList.Add(new Sims3.Gameplay.Objects.Urnstone.KillSim
        {
            Priority = new Sims3.Gameplay.Interactions.InteractionPriority { Level = "MaxDeath", Value = 1 },
            Cancelled = true,
            MustRun = true
        });
        queue.Lock();
        victim.ExitReason = Sims3.Gameplay.Actors.ExitReason.HigherPriorityNext;
        victim.SynchronizationLevel = Sims3.Gameplay.Actors.SyncLevel.Started;
        victim.SynchronizationTarget = reaper;
        string state = scene("the wait for each other");
        Require(state.StartsWith("queue [KillSim MaxDeath/0, KillSim MaxDeath/1 cancelled must-run], head locked, ")
            && state.Contains("exit reasons HigherPriorityNext, sync Started None with Sim 33 0x0000000000000033"), state);
        // A hidden tan reaction keeps the social from ending KillSim. The game orders it by these inputs.
        queue.InteractionList.Insert(1, new Sims3.Gameplay.ActorSystems.SimTemperature.GetSkinColorChange());
        log.Clear();
        observe();
        observe();
        Require(log.Count == 2 && log[0] == "OPENHOOD_LIVE_METEOR: Sim 31 0x0000000000000031 sun: hour 14.5, night False, "
            + "at (49, 0, 0), outside True, under a roof False, wears Swimwear, can tan True, tanned False, "
            + "temperature 45.5, air 90" && log[1].Contains("GetSkinColorChange(Suntanned) MaxDeath/0 must-run, "),
            string.Join("\n", log.ToArray()));
        // One unreadable input does not hide the others. A change of clothes counts before it is seen.
        victim.Motives = null;
        victim.mPendingOutfitInfo.Category = "Outerwear";
        var report = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveDeath", true)
            .GetMethod("ReportSun", BindingFlags.Instance | BindingFlags.NonPublic);
        log.Clear();
        report.Invoke(request, new object[] { victim });
        Require(log.Count == 1 && log[0].Contains("tanned False, temperature unreadable (")
            && log[0].Contains(" wears Outerwear, ") && log[0].EndsWith("), air 90"), string.Join("\n", log.ToArray()));
        victim.mActiveSwitchOutfitHelper = victim;
        log.Clear();
        report.Invoke(request, new object[] { victim });
        Require(log[0].Contains(" wears Swimwear, "), "the old clothes until the change is done");
        log.Clear();
        report.Invoke(request, new object[] { new Sims3.Gameplay.Actors.Sim(0x51) });
        Require(log[0].Contains(", outside unknown, under a roof unknown, "), log[0]);
        victim.Motives = new Sims3.Gameplay.Autonomy.Motives();
        queue.InteractionList.Clear();
        Require(scene("an empty queue").EndsWith("no KillSim in the queue"), "an empty queue");
    }

    // Each condition the game checks has its own name in the log.
    private static void VerifyRefusals(Func<Household, bool, object> request)
    {
        object reader = request(new Household(), true);
        var refusal = reader.GetType().GetMethod("Refusal", BindingFlags.Instance | BindingFlags.NonPublic);
        var cases = new Dictionary<string, Action<Sims3.Gameplay.Actors.Sim>>
        {
            { "an imaginary friend that is not real", sim => sim.Imaginary = true },
            { "an animal with a role", sim => sim.SimDescription.AssignedRole = new Sims3.Gameplay.Roles.NPCAnimal() },
            { "a time traveler", sim => sim.OccultManager.Traveler = true },
            { "a holographic projection", sim => sim.Projected = true },
            { "pregnant", sim => sim.SimDescription.IsPregnant = true },
            { "a ghost", sim => sim.SimDescription.IsGhost = true },
            { "no interaction queue", sim => sim.InteractionQueue = null },
            { "KillSim is already queued", sim => sim.InteractionQueue.Killing = true },
            { "a service Sim on the job", sim => sim.OnJob = true },
            { "on the world lot, outside every lot", sim => sim.LotCurrent.IsWorldLot = true },
            { "not selectable, with no selectable Sim on the lot", sim => sim.IsNPC = true },
            { "on a diving lot without diving", sim => sim.LotCurrent.IsDivingLot = true },
            { "a condition this trace does not know", sim => { } }
        };
        foreach (var entry in cases)
        {
            var sim = new Sims3.Gameplay.Actors.Sim(0x41);
            Require(refusal.Invoke(reader, new object[] { sim }) == null, "an ordinary Sim can be killed");
            entry.Value(sim);
            sim.Killable = false;
            Require((string)refusal.Invoke(reader, new object[] { sim }) == entry.Key, "expected: " + entry.Key);
        }
        reader.GetType().GetMethod("Stop", BindingFlags.Instance | BindingFlags.NonPublic).Invoke(reader, null);
    }

    private static void VerifyWorkload(Household saved)
    {
        const BindingFlags PrivateStatic = BindingFlags.Static | BindingFlags.NonPublic;
        var fixture = typeof(SavedProfileClockTests).Assembly;
        var adapter = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileSpeed", true);
        var bind = adapter.GetMethod("Bind", PrivateStatic);
        var useFastSpeed = (Action)bind.Invoke(null, new object[] { fixture, fixture });
        Require(Sims3.Gameplay.Gameflow.Requests == 0, "binding does not change the original speed");
        var workloadType = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.SavedProfileWorkload", true);
        var register = workloadType.GetMethod("Register", PrivateStatic);
        var prepare = workloadType.GetMethod("Prepare", PrivateStatic);
        var run = workloadType.GetMethod("Run", PrivateStatic);
        var advance = workloadType.GetMethod("Advance", PrivateStatic);
        var finish = workloadType.GetMethod("Finish", PrivateStatic);
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => advance.Invoke(null, new object[] { -1 }));

        bool ready = false;
        int frames = 0;
        register.Invoke(null, new object[]
        {
            fixture,
            saved,
            new Func<bool>(() => ready),
            useFastSpeed,
            new Action(() =>
            {
                Require(Sims3.Gameplay.Gameflow.CurrentGameSpeed == Sims3.SimIFace.Gameflow.GameSpeed.Triple,
                    "set the simulation driver's speed before its first frame");
                ++frames;
                SimClock.Counter += 28126;
            })
        });
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => run.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 0 && frames == 0,
            "do not request speed before scene readiness");
        ready = true;
        Household.ActiveHousehold = new Household();
        Rejects(() => prepare.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 0, "do not request speed for a different household");
        Household.ActiveHousehold = saved;
        Sims3.Gameplay.Gameflow.Locked = true;
        Rejects(() => prepare.Invoke(null, null));
        Rejects(() => run.Invoke(null, null));
        Require(Sims3.Gameplay.Gameflow.Requests == 1 && frames == 0,
            "do not start the workload when the original game rejects the speed request");
        Sims3.Gameplay.Gameflow.Locked = false;
        Require((long)prepare.Invoke(null, null) == 112500, "prepare 50 game hours");
        Rejects(() => typeof(BootTrace).GetMethod("SelectedActorGuid").Invoke(null, null));
        Rejects(() => typeof(BootTrace).GetMethod("CurrentGameSpeed").Invoke(null, null));
        Rejects(() => advance.Invoke(null, new object[] { 1 }));
        Require(frames == 0, "keyboard changes cannot alter a measured run");
        Require(BootTrace.AdvanceSavedFrame(-1) == 28126 && frames == 1, "window advances one real frame");
        Require((long)run.Invoke(null, null) == 112504 && frames == 4,
            "finish only after completed frames reach the clock target");
        Rejects(() => run.Invoke(null, null));
        var bindControls = adapter.GetMethod("BindSpeed", PrivateStatic);
        var controls = (Action<int>)bindControls.Invoke(null, new object[] { fixture, fixture, "User" });
        foreach (int level in new[] { 1, 0, 2, 3 })
        {
            controls(level);
            Require((int)Sims3.Gameplay.Gameflow.CurrentGameSpeed == level, "use the requested game speed");
        }
        Require(Sims3.Gameplay.Gameflow.UserRequests == 4, "preserve the user speed context");
        VerifyManualSpeed(controls);

        controls(0);
        Gameflow.Locked = true;
        var registerLive = workloadType.GetMethod("RegisterLive", PrivateStatic);
        registerLive.Invoke(null, new object[]
        {
            fixture, fixture, saved, 1UL, new Func<bool>(() => ready), new Action(() => { }), false
        });
        prepare.Invoke(null, null);
        Require(Gameflow.LastUserRequest == Speed.Normal && Gameflow.CurrentGameSpeed == Speed.Pause,
            "a transition can keep the interactive window paused at startup");
        Require(BootTrace.CurrentGameSpeed() == 0, "report the pause the transition kept, not the request");
        Gameflow.Locked = false;
        controls(3);
        Require(BootTrace.CurrentGameSpeed() == 3, "report a speed the game accepted");
        finish.Invoke(null, null);

        register.Invoke(null, new object[]
        {
            fixture, saved, new Func<bool>(() => ready), new Action(() => controls(1)),
            new Action(() => { throw new InvalidOperationException("unsupported live operation"); })
        });
        prepare.Invoke(null, null);
        Rejects(() => advance.Invoke(null, new object[] { -1 }));
        finish.Invoke(null, null);
        Rejects(() => advance.Invoke(null, new object[] { -1 }));
    }

    private static void VerifyManualSpeed(Action<int> controls)
    {
        int requests = Gameflow.UserRequests;
        controls(0);
        Require(Gameflow.CurrentGameSpeed == Speed.Pause, "first zero pauses");

        // Only Gameflow knows which speed to resume, including a change made
        // by the scripts between window commands.
        Gameflow.UserResult = Speed.Double;
        controls(0);
        Require(Gameflow.LastUserRequest == Speed.Pause && Gameflow.CurrentGameSpeed == Speed.Double,
            "second zero passes Pause again and keeps the game's result");
        Gameflow.UserResult = null;

        Gameflow.Locked = true;
        controls(0);
        controls(3);
        Require(Gameflow.CurrentGameSpeed == Speed.Double && Gameflow.UserRequests == requests + 4,
            "leave locked commands to the game without forcing or retrying");
        Gameflow.Locked = false;
        controls(1);
        Require(Gameflow.CurrentGameSpeed == Speed.Normal && Gameflow.UserRequests == requests + 5,
            "the next input after unlocking still works");

        foreach (int invalid in new[] { -1, 4 })
        {
            try
            {
                controls(invalid);
                throw new InvalidOperationException("Invalid manual speed accepted.");
            }
            catch (ArgumentOutOfRangeException) { }
        }
        Require(Gameflow.UserRequests == requests + 5, "invalid commands never reach Gameflow");
        Gameflow.FailUserCommand = true;
        Rejects(() => controls(2));
        Gameflow.FailUserCommand = false;
    }

    private static long Read(MethodInfo observe, object window)
    {
        return (long)observe.Invoke(window, null);
    }

    private static void Rejects(Action operation)
    {
        try
        {
            operation();
        }
        catch (TargetInvocationException error)
        {
            if (error.InnerException is InvalidOperationException)
                return;
            throw;
        }
        throw new InvalidOperationException("An invalid saved profiling window was accepted.");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        public ulong mValue;
    }

    public static class Simulator
    {
        public static readonly List<object> Tasks = new List<object>();
        public static ObjectGuid AddObject(object task)
        {
            Tasks.Add(task);
            return new ObjectGuid();
        }

        public static void RunTasks()
        {
            foreach (Sims3.Gameplay.OneShotFunctionTask task in Tasks)
                task.Function();
            Tasks.Clear();
        }
    }

    public static class Queries
    {
        public static readonly List<object> Urnstones = new List<object>();
        public static Array GetObjects(Type type)
        {
            return type == typeof(Sims3.Gameplay.Objects.Urnstone) ? Urnstones.ToArray() : null;
        }
    }

    public struct Vector3
    {
        public float x, y, z;
        public override string ToString() { return "(" + x + ", " + y + ", " + z + ")"; }
    }

    public class Gameflow
    {
        public enum GameSpeed
        {
            Pause = 0,
            Normal = 1,
            Double = 2,
            Triple = 3,
            Skip = 4
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public static class PlumbBob
    {
        public static Actors.Sim SelectedActor { get; set; }
    }
}

namespace Sims3.Gameplay.Actors
{
    public class ScriptObject
    {
        public SimIFace.ObjectGuid ObjectId { get; protected set; }
    }

    public sealed class Sim : ScriptObject
    {
        public Sim(ulong id)
        {
            ObjectId = new SimIFace.ObjectGuid { mValue = id };
            SimDescription = new CAS.SimDescription { FullName = "Sim " + id.ToString("x") };
            OccultManager = new ActorSystems.OccultManager();
            InteractionQueue = new ActorSystems.InteractionQueue();
            LotCurrent = new Core.Lot();
            Killable = true;
            InWorld = true;
        }

        public CAS.SimDescription SimDescription { get; set; }
        public ActorSystems.OccultManager OccultManager { get; private set; }
        public ActorSystems.InteractionQueue InteractionQueue { get; set; }
        public Core.Lot LotCurrent { get; private set; }
        public SimIFace.Vector3 Position
        {
            get { return new SimIFace.Vector3 { x = ObjectId.mValue }; }
        }

        public bool InWorld { get; set; }
        public bool IsNPC { get; set; }
        public bool Imaginary { get; set; }
        public bool Projected { get; set; }
        public bool OnJob { get; set; }
        public bool Killable { get; set; }
        public int Deaths { get; private set; }
        public object CurrentInteraction { get; set; }
        public ExitReason ExitReason { get; set; }
        public SyncLevel SynchronizationLevel = SyncLevel.Completed;
        public SyncRole SynchronizationRole = SyncRole.None;
        public Sim SynchronizationTarget;
        public enum SimFlags : uint { CurrentOutfitCanHaveSuntan = 4 }
        public bool FlagIsSet(SimFlags flags) { return flags == SimFlags.CurrentOutfitCanHaveSuntan; }
        public struct OutfitInfo { public string Category; }
        public OutfitInfo mVisibleOutfitInfo = new OutfitInfo { Category = "Swimwear" };
        public OutfitInfo mPendingOutfitInfo = new OutfitInfo { Category = "None" };
        public object mActiveSwitchOutfitHelper;
        public bool IsOutside { get { throw new InvalidOperationException("It can refuse and end the session."); } }
        public string CurrentOutfitCategory { get { throw new InvalidOperationException("It stores its answer."); } }
        public Autonomy.Motives Motives = new Autonomy.Motives();
        public ActorSystems.BuffManager BuffManager = new ActorSystems.BuffManager();
        public readonly List<Autonomy.InteractionObjectPair> Interactions = new List<Autonomy.InteractionObjectPair>();

        public sealed class DeathReaction
        {
            public sealed class Definition { }
        }

        public bool CanBeKilled()
        {
            return Killable && !SimDescription.IsPregnant && !InteractionQueue.Killing && !LotCurrent.IsWorldLot;
        }

        public bool Kill(CAS.SimDescription.DeathType type)
        {
            if (type != CAS.SimDescription.DeathType.Meteor)
                throw new InvalidOperationException("Expected the meteor's own death type.");
            ++Deaths;
            return true;
        }
    }

    public enum ExitReason { None = 0, HigherPriorityNext = 0x10 }
    public enum SyncLevel { Started, Completed }
    public enum SyncRole { None }
}

namespace Sims3.Gameplay.Seasons
{
    public static class SeasonsManager
    {
        public static bool Enabled { get { throw new InvalidOperationException("It creates the manager."); } }
        public static bool DEBUG_EnabledNoInstantiate { get { return true; } }
        public static float Temperature { get { return 90; } }
    }
}

namespace Sims3.Gameplay.Autonomy
{
    public enum CommodityKind { None, Temperature }

    public sealed class Motives
    {
        public float GetValue(CommodityKind kind) { return kind == CommodityKind.Temperature ? 45.5f : 0; }
    }

    public sealed class InteractionObjectPair
    {
        public InteractionObjectPair(object definition) { InteractionDefinition = definition; }
        public object InteractionDefinition { get; private set; }
    }
}

namespace Sims3.Gameplay.Interactions
{
    public struct InteractionPriority
    {
        public string Level;
        public float Value;
    }
}

namespace Sims3.Gameplay.ActorSystems
{
    public enum BuffNames { None, Suntanned }

    public class GenericManager
    {
        public bool HasElement(ulong guid) { throw new InvalidOperationException("Wrong overload."); }
    }

    // The game hides the inherited method behind one of its own.
    public sealed class BuffManager : GenericManager
    {
        public bool HasElement(BuffNames buff) { return buff != BuffNames.Suntanned; }
    }

    public static class SimTemperature
    {
        public sealed class GetSkinColorChange
        {
            public sealed class Definition { public readonly BuffNames BuffToAdd = BuffNames.Suntanned; }
            public readonly Definition InteractionDefinition = new Definition();
            public bool Cancelled { get { return false; } }
            public bool MustRun { get { return true; } }
            public Interactions.InteractionPriority GetPriority()
            {
                return new Interactions.InteractionPriority { Level = "MaxDeath" };
            }
        }
    }

    public sealed class OccultManager
    {
        public enum OccultTypes
        {
            TimeTraveler = 1
        }

        public bool Traveler { get; set; }
        public bool HasOccultType(OccultTypes type) { return Traveler; }
    }

    public sealed class OccultImaginaryFriend
    {
        public bool IsReal { get { return false; } }
        public static bool TryGetOccultFromSim(Actors.Sim sim, out OccultImaginaryFriend occult)
        {
            occult = sim.Imaginary ? new OccultImaginaryFriend() : null;
            return sim.Imaginary;
        }
    }

    public sealed class InteractionQueue
    {
        private bool mIsHeadInteractionLocked;
        public readonly List<object> InteractionList = new List<object>();
        public object RunningInteraction { get; set; }
        public object TransitionInteraction { get; set; }
        public void Lock() { mIsHeadInteractionLocked = !mIsHeadInteractionLocked; }
        public bool Killing { get; set; }
        public bool HasInteractionOfType(Objects.Urnstone.KillSim.Definition id) { return Killing; }
        public bool HasInteractionOfType(Type type) { throw new InvalidOperationException("Wrong overload."); }
    }
}

namespace Sims3.Gameplay.Core
{
    public sealed class Lot
    {
        public bool IsWorldLot { get; set; }
        public bool IsDivingLot { get; set; }
    }
}

namespace Sims3.Gameplay.Roles
{
    public class NPCAnimal { }
}

namespace Sims3.Gameplay.Situations
{
    public static class HolographicProjectionSituation
    {
        public static bool IsSimHolographicallyProjected(Actors.Sim sim) { return sim.Projected; }
    }
}

namespace Sims3.Gameplay.Services
{
    public static class ServiceSituation
    {
        public static bool IsSimOnJob(Actors.Sim sim) { return sim.OnJob; }
        public static Situation Current;
        public static Situation FindServiceSituationInvolving(Actors.Sim sim) { return Current; }
    }

    public sealed class Situation
    {
        public object Child { get; set; }
    }

    public sealed class GrimReaperSituation
    {
        public sealed class ReapSoul
        {
            public sealed class Definition { }
            private enum DeathProgress { NormalStarted }
            private readonly DeathProgress mDeathProgress = DeathProgress.NormalStarted;
            public Actors.Sim Target { get; set; }
            public override string ToString() { return mDeathProgress.ToString(); }
        }
    }

    public sealed class GrimReaper
    {
        public static GrimReaper Instance { get; set; }
        public readonly List<CAS.SimDescription> Pool = new List<CAS.SimDescription>();
    }
}

namespace Sims3.Gameplay.Objects
{
    public class Urnstone
    {
        public Urnstone(ulong id) { ObjectId = new SimIFace.ObjectGuid { mValue = id }; }
        public SimIFace.ObjectGuid ObjectId { get; private set; }
        public CAS.SimDescription DeadSimsDescription { get; set; }

        public sealed class KillSim
        {
            public Interactions.InteractionPriority Priority = new Interactions.InteractionPriority { Level = "MaxDeath" };
            public bool Cancelled { get; set; }
            public bool MustRun { get; set; }
            public Interactions.InteractionPriority GetPriority() { return Priority; }
            public sealed class Definition { }
            public static readonly Definition Singleton = new Definition();
        }
    }
}

namespace Sims3.Gameplay.Objects.Miscellaneous
{
    public static class Meteor
    {
        public static readonly List<SimIFace.Vector3> Strikes = new List<SimIFace.Vector3>();
        public static void TriggerMeteorEvent(SimIFace.Vector3 position) { Strikes.Add(position); }
        public static void TriggerMeteorEvent(SimIFace.Vector3 position, bool telescope, bool notify)
        {
            throw new InvalidOperationException("Expected the game's one-argument entry point.");
        }
    }
}

namespace ScriptCore
{
    public sealed class ScriptProxy
    {
        public bool Broken;
        private object target;
        public object Target
        {
            get { if (Broken) throw new InvalidOperationException("No target."); return target; }
            set { target = value; }
        }
    }

    public static class ExceptionTrap
    {
        public delegate void ScriptError(ScriptProxy proxy, Exception error);
        public static ScriptError OnScriptError;
    }
}

namespace Sims3.Gameplay
{
    public delegate void Function();

    public sealed class OneShotFunctionTask
    {
        public OneShotFunctionTask(Function function) { Function = function; }
        public Function Function { get; private set; }
    }
}

namespace Sims3.Gameplay
{
    public static class Gameflow
    {
        public enum SetGameSpeedContext
        {
            User = 2,
            Automation = 3
        }

        public static bool Locked { get; set; }
        public static int Requests { get; private set; }
        public static int UserRequests { get; private set; }
        public static Speed LastUserRequest { get; private set; }
        public static Speed? UserResult { get; set; }
        public static bool FailUserCommand { get; set; }
        public static SimIFace.Gameflow.GameSpeed CurrentGameSpeed { get; private set; }

        public static void SetGameSpeed(SimIFace.Gameflow.GameSpeed speed, SetGameSpeedContext context)
        {
            if (context == SetGameSpeedContext.User)
            {
                ++UserRequests;
                LastUserRequest = speed;
                if (FailUserCommand)
                    throw new InvalidOperationException("The original speed handler failed.");
                if (!Locked)
                    CurrentGameSpeed = UserResult ?? speed;
                return;
            }
            if (context != SetGameSpeedContext.Automation || speed != SimIFace.Gameflow.GameSpeed.Triple)
                throw new InvalidOperationException("Expected a sustained profile speed in Automation context.");
            ++Requests;
            if (!Locked)
                CurrentGameSpeed = speed;
        }

        public static void SetGameSpeed(SimIFace.Gameflow.GameSpeed speed, bool force)
        {
            throw new InvalidOperationException("The workload should use the public context-based overload.");
        }
    }
}

namespace Sims3.Gameplay.CAS
{
    public sealed class Household
    {
        public static Household ActiveHousehold { get; set; }
        public readonly List<Actors.Sim> AllActors = new List<Actors.Sim>();
    }

    public sealed class SimDescription
    {
        public enum DeathType : uint
        {
            None = 0,
            Meteor = 7
        }

        public string FullName { get; set; }
        public object AssignedRole;
        public bool IsPregnant { get; set; }
        public bool IsGhost { get; set; }
        public bool CanBeKilledOnJob { get; set; }
        public DeathType DeathStyle { get { return DeathType.None; } }
        public bool IsDead { get; set; }
        public Actors.Sim CreatedSim { get; set; }
    }
}

namespace Sims3.Gameplay.Utilities
{
    public enum TimeUnit
    {
        Hours = 2
    }

    public sealed class SimClockUtils
    {
        private static SimClockUtils sSingleton;
        public static void Activate() { if (sSingleton == null) sSingleton = new SimClockUtils(); }
    }

    public static class SimClock
    {
        internal static long StartTicks { get; set; }
        public static long TicksAdvanced { get; set; }
        public static long Counter { get; set; }
        public static long CurrentTicks { get { return StartTicks + TicksAdvanced + Counter; } }
        public static float HoursPassedOfDay { get { return 14.5f; } }
        public static bool IsNightTime() { return false; }

        public static long ConvertToTicks(float interval, TimeUnit unit)
        {
            if (unit != TimeUnit.Hours)
                throw new ArgumentOutOfRangeException("unit");
            return (long)(interval * 2250);
        }
    }
}

namespace Sims3.Gameplay
{
    public static class GameStates
    {
        public static bool IsLiveState { get { return true; } }
        public static object GetInWorldSubState() { return null; }
    }
}

namespace Sims3.SimIFace
{
    public static class LoadSaveManager
    {
        public static System.IDisposable GetCurrentSaveGameInfo() { return null; }
    }
}
