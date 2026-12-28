using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.RegularExpressions;
using OpenHood.Compat;
using Sims3.Gameplay;
using Sims3.Gameplay.Abstracts;
using Sims3.Gameplay.ActorSystems;
using Sims3.Gameplay.Actors;
using Sims3.Gameplay.CAS;
using Sims3.Gameplay.Careers;
using Sims3.Gameplay.Core;
using Sims3.Gameplay.Objects.HobbiesSkills;
using Sims3.Gameplay.Objects.Vehicles;
using Sims3.Gameplay.PetSystems;
using Sims3.Gameplay.Services;
using Sims3.Gameplay.Situations;
using Sims3.Gameplay.Utilities;
using Sims3.SimIFace;
using Sims3.SimIFace.CAS;
using Sims3.UI;
using Sims3.UI.CAS;
using Sims3.UI.GameEntry;

public static class LiveEventsTests
{
    private const BindingFlags Any =
        BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    private const string Start = "OPENHOOD_LIVE_EVENT: ";
    private const long Minute = 10;
    private static readonly List<string> Log = new List<string>();
    private static Sim ada;
    private static Household home;

    // With the folder of the extracted script DLLs as its argument, the check
    // resolves every member the events use in the game's own assemblies.
    public static int Main(string[] arguments)
    {
        VerifyTable();
        if (arguments.Length == 1)
        {
            VerifyInstalledMembers(arguments[0]);
            return 0;
        }
        VerifyBurglar();
        VerifyServices();
        VerifyUfo();
        VerifyRefusals();
        VerifyMeteors();
        VerifyBreakdown();
        VerifyDebugInteraction();
        VerifyQueue();
        VerifyDeath();
        VerifyStory();
        VerifyFailures();
        VerifyOpenEvents();
        VerifyEditor();
        VerifyEditorRefusals();
        VerifyHouseholdChoice();
        VerifyMoveIn();
        VerifyHouseParty();
        VerifyPartyPolice();
        VerifyArrest();
        VerifyFame();
        VerifyWatch();
        VerifyAlarm();
        VerifyBuffEnd();
        VerifyWork();
        VerifyStorm();
        VerifyWildHorse();
        VerifyAccident();
        VerifyAnotherDeath();
        VerifyExplosion();
        VerifyTemperature();
        VerifyTimeTraveler();
        Console.WriteLine("Live events check passed.");
        return 0;
    }

    // The burglar comes minutes after the request and is followed to the end.
    private static void VerifyBurglar()
    {
        object events = Request("burglar@3");
        var burglar = Service.Add("Burglar");
        Observe(events, 2);
        Require(Simulator.Tasks.Count == 0 && Log.Count == 0, "nothing happens before the minute");
        Observe(events, 3);
        Require(Simulator.Tasks.Count == 1 && burglar.Calls.Count == 0, "no game call outside a script task");
        Observe(events, 4);
        Simulator.RunTasks();
        Require(burglar.Calls.Count == 1 && burglar.Calls[0] == "lot 7 True 1", "ask the service as the cheat does");
        RequireOnly("EVENT_START 1 burglar@3 in game minute 4: Burglar is requested for the home lot");
        Observe(events, 5);
        Require(Log.Count == 0, "an unchanged state is not logged again");

        var thief = new Sim("Bo Thief", 2);
        var visit = new BurglarSituation(burglar, ada.LotHome) { Worker = thief };
        burglar.IsRequested = false;
        Observe(events, 6);
        RequireOnly("EVENT_STATE 1 burglar@3 BurglarSituation; participants Bo Thief 0x0000000000000002");
        Require(Focus(events) == 2, "show the Sim that came");
        visit.Child = new BurglarSituation.Steal();
        visit.Helpers.Add(ada);
        Observe(events, 7);
        RequireOnly("EVENT_STATE 1 burglar@3 BurglarSituation/Steal; participants Bo Thief 0x0000000000000002, "
            + "Ada Lane 0x0000000000000001");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(visit);
        Observe(events, 9);
        RequireOnly("EVENT_END 1 burglar@3 after 5 game minutes: the last ServiceSituation is over; participants "
            + "Bo Thief 0x0000000000000002, Ada Lane 0x0000000000000001");
        Require(Focus(events) == 0, "show nobody of an event that is over");
        Observe(events, 10);
        Stop(events);
        Require(Log.Count == 0, "an event ends once");

        // A situation that was there before belongs to nobody's request, but a
        // service that is on the way already is followed and not asked again.
        events = Request("burglar,repo-man");
        var repo = Service.Add("Repoman");
        new ServiceSituation(repo, ada.LotHome) { Worker = thief };
        burglar = Service.Add("Burglar");
        burglar.IsRequested = true;
        new BurglarSituation(burglar, ada.LotHome) { Worker = thief };
        Observe(events, 1);
        Simulator.RunTasks();
        Require(burglar.Calls.Count == 0, "do not ask a service twice");
        Require(Log.Count == 2 && Logged("EVENT_START 1 burglar in game minute 1: BurglarSituation; participants Bo Thief")
            && Logged("EVENT_START 2 repo-man in game minute 1: Repoman is requested for the home lot"),
            "one line for each event");
        Require(home.DelinquentFunds == 5000 && repo.Calls.Count == 1, "the repo man comes for unpaid bills");
    }

    // Another service, and the same one on another lot, belong to other events.
    private static void VerifyServices()
    {
        object events = Request("burglar@1,repo-man@2");
        var burglar = Service.Add("Burglar");
        var repo = Service.Add("Repoman");
        Observe(events, 1);
        Simulator.RunTasks();
        Observe(events, 2);
        Simulator.RunTasks();
        Log.Clear();

        var elsewhere = new BurglarSituation(burglar, new Lot(8)) { Worker = new Sim("Al Other", 4) };
        var debt = new ServiceSituation(repo, ada.LotHome) { Worker = new Sim("Rex Repo", 3) };
        repo.IsRequested = false;
        Observe(events, 3);
        RequireOnly("EVENT_STATE 2 repo-man@2 ServiceSituation; participants Rex Repo 0x0000000000000003");
        var theft = new BurglarSituation(burglar, ada.LotHome) { Worker = new Sim("Bo Thief", 2) };
        burglar.IsRequested = false;
        Observe(events, 4);
        RequireOnly("EVENT_STATE 1 burglar@1 BurglarSituation; participants Bo Thief 0x0000000000000002");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(theft);
        Observe(events, 5);
        RequireOnly("EVENT_END 1 burglar@1 after 4 game minutes: the last ServiceSituation is over; "
            + "participants Bo Thief 0x0000000000000002");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(debt);
        Observe(events, 6);
        RequireOnly("EVENT_END 2 repo-man@2 after 4 game minutes: the last ServiceSituation is over; "
            + "participants Rex Repo 0x0000000000000003");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(elsewhere);
    }

    // The game's own test of the invasion chooses the UFO.
    private static void VerifyUfo()
    {
        GameUtils.Packs.Add(ProductVersion.EP8);
        LotManager.AllLots.Add(new Lot(7));
        LotManager.AllLots.Add(new Lot(9) { IsCommunityLot = true });
        Queries.Objects.Clear();
        object events = Request("ufo,ufo@2,ufo@3");
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 ufo there is no UFO in the world; needs EP8, a UFO with laser cannons ");

        var plain = new CarUFO(20);
        Queries.Objects.Add(plain);
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 2 ufo@2 the game's own test of InvadeCommunityLot answers Def_TestFailed "
            + "(needs lasers); needs EP8, a UFO with laser cannons ");
        Require(!plain.HasJig, "a refused invasion leaves nothing behind");

        var armed = new CarUFO(21) { LaserCannons = true };
        Queries.Objects.Add(armed);
        Observe(events, 3);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 3 ufo@3 in game minute 3: UFOInvasionSituation; "
            + "participants Ada Lane 0x0000000000000001");
        Require(!plain.HasJig && armed.HasJig && UFOInvasionSituation.Last == "lot 9 UFO 21", "the armed UFO invades");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Clear();
    }

    private static void VerifyRefusals()
    {
        // Every refusal says what failed, and the other events still run.
        object events = Request("dragon,weather,service:chef,meteor,birthday:x@2");
        Service.Add("Maid");
        Require(Log.Count == 1 && Logged("EVENT_REFUSED 1 dragon is no known event; known are meteor, "),
            "an unknown name shows the known ones");
        GameUtils.Packs.Clear();
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Logged("EVENT_REFUSED 2 weather expansion EP8 is not installed; needs EP8 and a town with seasons"),
            "name the missing expansion");
        Require(Logged("EVENT_REFUSED 3 service:chef 'chef' is unknown; known are Maid; needs "), "name the arguments");
        Require(Logged("EVENT_REFUSED 4 meteor expansion EP2 is not installed; needs EP2"), "name the other expansion");
        Require(Log.Count == 4, "one line for each refusal");
        Stop(events);

        PlumbBob.SelectedActor = null;
        home.AllActors.Clear();
        GameUtils.Packs.Add(ProductVersion.EP2);
        events = Request("meteor", false);
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 meteor the household has no Sim in the world; "
            + "needs EP2 and a free place near the selected Sim");
    }

    // The game finds no place for a meteor in a house, so the event looks for
    // open ground of the home lot when the selected Sim is indoors.
    private static void VerifyMeteors()
    {
        GameUtils.Packs.Add(ProductVersion.EP2);
        GameUtils.Packs.Add(ProductVersion.EP11);
        const string aim = ", aimed at the mailbox of the home lot because the selected Sim is indoors";
        foreach (string name in new[] { "Meteor", "MeteorShower" })
        {
            string request = name == "Meteor" ? "meteor" : "meteor-shower";
            Require(Drop(request, true, true) == 1, "a Sim outside is the target");
            Require(Log.Count == 1 && Log[0] == Start + "EVENT_START 1 " + request + " in game minute 1: 1 new "
                + name + " in the world", "nothing else to say about a Sim outside");

            Require(Drop(request, false, true) == 9, "the mailbox replaces a Sim indoors");
            RequireOnly("EVENT_START 1 " + request + " in game minute 1: 1 new " + name + " in the world" + aim);

            // Without a mailbox the game still decides about the Sim's own place.
            Require(Drop(request, false, false) == 1, "a lot without a mailbox keeps the Sim");
            Log.Clear();
            Drop(request, false, true, true);
            Require(Log.Count == 1 && Logged("EVENT_REFUSED 1 " + request + " the game found no place for the meteor")
                && Log[0].Contains(" at 9" + aim + "; needs "), "the refusal names the point");
        }
        Queries.Objects.Clear();
    }

    private static float Drop(string request, bool outside, bool mailbox, bool refuse = false)
    {
        Queries.Objects.Clear();
        object events = Request(request);
        ada.IsOutside = outside;
        ada.Position = new Vector3 { x = 1 };
        ada.LotHome.Mailbox = mailbox ? new Mailbox(90) { IsOutside = true, Position = new Vector3 { x = 9 } } : null;
        Sims3.Gameplay.Objects.Miscellaneous.Meteor.Refuse = refuse;
        Observe(events, 1);
        Simulator.RunTasks();
        return Sims3.Gameplay.Objects.Miscellaneous.Meteor.Last;
    }

    // A scratch on a chair counts as a fault as well, but no repairman mends it.
    private static void VerifyBreakdown()
    {
        var chair = new Chair();
        var shower = new Shower();
        object events = Request("breakdown,breakdown:chair@2");
        Queries.Objects.Clear();
        Queries.Objects.AddRange(new object[] { chair, shower });
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 breakdown in game minute 1: Shower is broken");
        Require(shower.Repairable.Broken && !chair.Repairable.Broken, "the first fault a repairman mends");
        shower.Repairable.Broken = false;
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Logged("EVENT_END 1 breakdown after 1 game minutes: Shower is repaired")
            && Logged("EVENT_START 2 breakdown:chair@2 in game minute 2: Chair is broken"), "a named chair is broken");
        Queries.Objects.Clear();
    }

    private sealed class Chair : Sims3.Gameplay.Abstracts.GameObject
    {
        public Chair() : base(41) { Repairable.Scratch = true; }
    }

    private sealed class Shower : Sims3.Gameplay.Abstracts.GameObject
    {
        public Shower() : base(42) { }
    }

    // The game's own test decides, and its answer is the refusal.
    private static void VerifyDebugInteraction()
    {
        object events = Request("birthday");
        Cheats.TriggerAgeTransition.Answer = Sims3.Gameplay.Interactions.InteractionTestResult.Def_TestFailed;
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 birthday the game's own test of TriggerAgeTransition answers Def_TestFailed "
            + "(does not age); needs a Sim that ages, in the home town");

        events = Request("birthday");
        Cheats.TriggerAgeTransition.Answer = Sims3.Gameplay.Interactions.InteractionTestResult.Pass;
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 birthday in game minute 1: is still Teen; participants Ada Lane 0x0000000000000001");
        ada.SimDescription.Age = CASAgeGenderFlags.Adult;
        Observe(events, 2);
        RequireOnly("EVENT_END 1 birthday after 1 game minutes: was Teen, is Adult; "
            + "participants Ada Lane 0x0000000000000001");
    }

    private static void VerifyQueue()
    {
        object events = Request("lightning");
        GameUtils.Packs.Add(ProductVersion.EP8);
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 lightning in game minute 1: Ada Lane 0x0000000000000001 waits for "
            + "GetStruckByLightning; participants Ada Lane 0x0000000000000001");
        ada.InteractionQueue.InteractionList.RemoveAt(0);
        Observe(events, 2);
        RequireOnly("EVENT_STATE 1 lightning Ada Lane 0x0000000000000001 runs GetStruckByLightning");
        ada.InteractionQueue.InteractionList.Clear();
        Observe(events, 3);
        RequireOnly("EVENT_END 1 lightning after 2 game minutes: GetStruckByLightning left the queue; "
            + "participants Ada Lane 0x0000000000000001");
    }

    private static void VerifyDeath()
    {
        object events = Request("death:old-age,death:Thirst@2");
        GameUtils.Packs.Add(ProductVersion.EP3);
        Observe(events, 1);
        Simulator.RunTasks();
        Require(ada.Killed == "OldAge", "the name chooses the cause");
        RequireOnly("EVENT_START 1 death:old-age in game minute 1: alive, KillSim is not in the queue; "
            + "participants Ada Lane 0x0000000000000001");
        ada.SimDescription.DeathStyle = SimDescription.DeathType.OldAge;
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Log.Count == 2 && Logged("EVENT_STATE 1 death:old-age dead of OldAge")
            && Logged("EVENT_REFUSED 2 death:Thirst@2 Thirst takes only a vampire"), "follow one, refuse the other");
        Log.Clear();
        ada.HasBeenDestroyed = true;
        Observe(events, 3);
        RequireOnly("EVENT_END 1 death:old-age after 2 game minutes: dead of OldAge, the Sim is out of the world; "
            + "participants Ada Lane 0x0000000000000001");
    }

    // The town's action names the Sims it chose, by identifier or household.
    private static void VerifyStory()
    {
        object events = Request("story,story:kill-elder@2,story:move-out@3");
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 story it takes an argument; known are Kill Elder, Move Out; needs ");
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Log.Count == 2 && Logged("EVENT_START 2 story:kill-elder@2 in game minute 2: Kill Elder was carried out; "
            + "participants Cy Old, Di Old") && Logged("EVENT_END 2 "), "name who was chosen");
        Log.Clear();
        Observe(events, 3);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 3 story:move-out@3 Move Out found nobody in the town it fits; needs ");
    }

    private static void VerifyFailures()
    {
        // The game drops an exception of its task, the log keeps it.
        object events = Request("burglar,service:maid,repo-man@2");
        Service.Add("Burglar").Error = "no\r\nburglar";
        Service.Add("Maid");
        Service.Add("Repoman");
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Simulator.Dropped == 1 && Logged("EVENT_FAILED 1 burglar System.InvalidOperationException: no | burglar")
            && Logged("EVENT_START 2 service:maid in game minute 1: "), "one failure leaves the others alone");
        Log.Clear();

        // Without a task there is no event, but there still is a session.
        Simulator.Refuse = true;
        Observe(events, 2);
        Require(Log.Count == 1 && Logged("EVENT_FAILED 3 repo-man@2 System.InvalidOperationException: no task"),
            "a task the game refuses ends only its event");
        Simulator.Refuse = false;
        Log.Clear();

        // The first look at the state can fail as well.
        events = Request("burglar");
        Service.Add("Burglar").ErrorAfterRequest = "no state";
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Simulator.Dropped == 0, "the log has the error, the task has none");
        RequireOnly("EVENT_OPEN 1 burglar its state cannot be read: System.InvalidOperationException: no state");
        Stop(events);
        Require(Log.Count == 0, "the event is closed already");

        events = Request("service:maid");
        Service.Add("Maid");
        Observe(events, 1);
        Simulator.RunTasks();
        Log.Clear();
        Service.AllServices[0].Error = "the scene is gone";
        Observe(events, 3);
        RequireOnly("EVENT_OPEN 1 service:maid its state cannot be read: "
            + "System.InvalidOperationException: the scene is gone");
    }

    // One final line for every event that did not end.
    private static void VerifyOpenEvents()
    {
        object events = Request("burglar,service:maid@2,repo-man@60");
        Service.Add("Burglar");
        Service.Add("Maid");
        Observe(events, 1);
        Simulator.RunTasks();
        Observe(events, 2);
        Log.Clear();
        Service.AllServices[0].Error = "nothing of the game may be read here";
        Stop(events);
        Require(Log.Count == 3 && Logged("EVENT_OPEN 1 burglar Burglar is requested for the home lot")
            && Logged("EVENT_OPEN 2 service:maid@2 the call of the game has not returned")
            && Logged("EVENT_OPEN 3 repo-man@60 not due before minute 60"), "name the state at the end of the run");
        Log.Clear();
        Simulator.RunTasks();
        Require(Log.Count == 0, "a task that runs after the end asks for nothing");
    }

    // Only grown Sims of other homes are guests.
    private static void VerifyHouseParty()
    {
        object events = Request("house-party:2,house-party:9@2,house-party:x@3");
        for (ulong id = 2; id < 6; id++)
            LotManager.Actors.Add(new Sim("Guest " + id, id) { LotHome = id == 2 ? ada.LotHome : new Lot(id) });
        LotManager.Actors[2].SimDescription.YoungAdultOrAbove = false;
        SimClock.Time.Ticks = 100;
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 house-party:2 in game minute 1: HouseParty; participants Ada Lane 0x0000000000000001");
        var party = (HouseParty)Sims3.Gameplay.Autonomy.Situation.sAllSituations.Find(item => item is HouseParty);
        Require(party.Lot == ada.LotHome && party.Invited == "Guest 4, Guest 5" && party.Starts == 160,
            "the guests come in an hour: " + party.Invited + " at " + party.Starts);
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 2 house-party:9@2 only 2 such Sims are in the world; needs ");
        Observe(events, 3);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 3 house-party:x@3 'x' is no number of guests; needs ");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(party);
        Observe(events, 4);
        RequireOnly("EVENT_END 1 house-party:2 after 3 game minutes: the last HouseParty is over; ");
    }

    // The police are called to a juice party that goes on, not to any other.
    private static void VerifyPartyPolice()
    {
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Clear();
        GameUtils.Packs.Add(ProductVersion.EP9);
        object events = Request("party-police,kegger:1@2,party-police@3");
        LotManager.Actors.Add(new Sim("Guest", 2) { LotHome = new Lot(2) });
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 party-police no juice party goes on; needs ");
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 2 kegger:1@2 in game minute 2: JuiceKeggerParty; participants Ada Lane");
        var party = (JuiceKeggerParty)Sims3.Gameplay.Autonomy.Situation.sAllSituations.Find(item => item is JuiceKeggerParty);
        Observe(events, 3);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 3 party-police@3 in game minute 3: the police are called");
        var police = new PoliceBreakJuiceKeggerPartySituation(party.Lot);
        Observe(events, 4);
        RequireOnly("EVENT_STATE 3 party-police@3 PoliceBreakJuiceKeggerPartySituation");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(police);
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(party);
        Observe(events, 5);
        Require(Log.Count == 2 && Logged("EVENT_END 3 party-police@3 after 2 game minutes: the last "
            + "PoliceBreakJuiceKeggerPartySituation is over"), "follow the police to the end");
    }

    // The selected Sim is at home, so the Sim that is inside a building goes.
    private static void VerifyArrest()
    {
        object events = Request("arrest,arrest@2");
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 arrest no Sim is inside such a building; needs ");
        var work = new Lot(4);
        LotManager.Actors.Add(new Sim("Di Clerk", 2)
        {
            RabbitHoleCurrent = new Sims3.Gameplay.Abstracts.RabbitHole(9) { LotCurrent = work }
        });
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 2 arrest@2 in game minute 2: SimArrestSituation; participants Di Clerk");
        Require(Sims3.Gameplay.Autonomy.Situation.sAllSituations.Exists(item => item is SimArrestSituation && item.Lot == work),
            "the police go to the building");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Clear();
    }

    private static void VerifyFame()
    {
        GameUtils.Packs.Add(ProductVersion.EP3);
        object events = Request("celebrity,celebrity:9@2,celebrity:5@3");
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Log.Count == 2 && Logged("EVENT_END 1 celebrity after 0 game minutes: the Sim has 3 stars; "
            + "participants Ada Lane"), "the fame is there at once");
        Log.Clear();
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 2 celebrity:9@2 '9' is no level from 0 to 5; needs ");
        ada.SimDescription.CelebrityManager.Closed = true;
        Observe(events, 3);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 3 celebrity:5@3 the game does not let Ada Lane 0x0000000000000001 be famous; needs ");
    }

    // A session that loads a save in the middle of an event sees its end.
    private static void VerifyWatch()
    {
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Clear();
        object events = Request("watch:burglar-situation,watch:x@2,watch:x@4");
        var theft = new BurglarSituation(Service.Add("Burglar"), ada.LotHome) { Worker = new Sim("Bo Thief", 2) };
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 watch:burglar-situation in game minute 1: BurglarSituation; "
            + "participants Bo Thief 0x0000000000000002");
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 2 watch:x@2 'x' is unknown; known are BurglarSituation; needs ");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(theft);
        Observe(events, 3);
        RequireOnly("EVENT_END 1 watch:burglar-situation after 2 game minutes: ");
        Observe(events, 4);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 3 watch:x@4 no situation goes on; needs ");

        // The name of the pack before a name can be left out.
        events = Request("watch:fair");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Add(new EP8_Fair());
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 watch:fair in game minute 1: EP8_Fair");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Clear();
    }

    private sealed class EP8_Fair : Sims3.Gameplay.Autonomy.Situation
    {
        public EP8_Fair() : base(ada.LotHome) { }
    }

    // The first alarm due that calls the method rings, in the town or on a lot.
    private static void VerifyAlarm()
    {
        object events = Request("alarm:holiday-is-over,alarm:nothing@2");
        SimClock.Time.Ticks = 100;
        var town = AlarmManager.Global;
        town.Add(1, 400, HolidayIsOver);
        town.Add(2, 110, VerifyAlarm);
        var lot = new Lot(9) { AlarmManager = new AlarmManager() };
        lot.AlarmManager.Add(3, 300, HolidayIsOver);
        LotManager.AllLots.Clear();
        LotManager.AllLots.Add(ada.LotHome);
        LotManager.AllLots.Add(lot);
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Log.Count == 2 && Logged("EVENT_END 1 alarm:holiday-is-over after 0 game minutes: "
            + "LiveEventsTests.HolidayIsOver is called now, not in 200 minutes"), "name the method and its time");
        Require(lot.AlarmManager.Moved == "3 to 0" && town.Moved == null, "only the first one due is moved");
        Log.Clear();
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 2 alarm:nothing@2 no alarm calls nothing; the alarms call HolidayIsOver, VerifyAlarm; needs ");
        LotManager.AllLots.Clear();
    }

    private static void HolidayIsOver() { }

    private static void VerifyBuffEnd()
    {
        object events = Request("buff-end:Germy,buff-end:on-fire@2");
        var cold = new BuffInstance { mTimeoutCount = 900 };
        ada.BuffManager.List[BuffNames.Germy] = cold;
        ada.BuffManager.List[BuffNames.OnFire] = new BuffInstance { mTimeoutCount = -1 };
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 buff-end:Germy in game minute 1: has Germy; ");
        Require(cold.mTimeoutCount == 0, "the game ends it, not the request");
        ada.BuffManager.List.Remove(BuffNames.Germy);
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Log.Count == 2 && Logged("EVENT_END 1 buff-end:Germy after 1 game minutes: Germy is over")
            && Logged("EVENT_REFUSED 2 buff-end:on-fire@2 OnFire has no end of its own now"), "a fire goes on");
    }

    // The selected Sim has no work, the child of the household goes to school.
    private static void VerifyWork()
    {
        object events = Request("career-event,career-event@2");
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 career-event Ada Lane 0x0000000000000001 has no career or school of that kind; needs ");
        var school = new Career();
        home.AllActors.Add(new Sim("Cid Lane", 2) { OccupationOrSchool = school });
        Observe(events, 2);
        Simulator.RunTasks();
        Require(school.Ran == 1 && Logged("EVENT_END 2 career-event@2 after 0 game minutes: Career ran EventDaily; "
            + "participants Cid Lane 0x0000000000000002"), "take the one with work");
        events = Request("job:medical,job@2,job:criminal@3");
        for (int minute = 1; minute < 4; minute++)
        {
            Observe(events, minute);
            Simulator.RunTasks();
        }
        Require(ada.Job == OccupationNames.Business
            && Logged("EVENT_REFUSED 1 job:medical the town has no workplace for Medical; needs ")
            && Logged("EVENT_END 2 job@2 after 0 game minutes: works in Business; participants Ada Lane ")
            && Logged("EVENT_REFUSED 3 job:criminal@3 the game gives no such work; needs "), "take a job");
    }

    // The kind and the intensity of the weather reach the game together.
    private static void VerifyStorm()
    {
        GameUtils.Packs.Add(ProductVersion.EP8);
        Sims3.Gameplay.Seasons.SeasonsManager.CurrentWeather = Weather.Sunny;
        object events = Request("weather:snow-heavy,weather:fog-heavy@2");
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Sims3.Gameplay.Seasons.SeasonsManager.Forced == "Snow Heavy 3", "three hours of heavy snow");
        RequireOnly("EVENT_START 1 weather:snow-heavy in game minute 1: the weather is Sunny, Snow is requested");
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Logged("EVENT_REFUSED 2 weather:fog-heavy@2 'fog-heavy' is unknown"), "only rain and snow have a strength");
    }

    // The game fills the pool of wild horses last, so an empty one is filled
    // by the game's own creator, but only where the town may have them.
    private static void VerifyWildHorse()
    {
        GameUtils.Packs.Add(ProductVersion.EP5);
        PetPoolConfig.Allowed = false;
        object events = Request("wild-horse,wild-horse@2");
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 wild-horse the game keeps no WildHorse in this town; needs EP5");
        Require(PetPoolManager.Pool.Count == 0, "nothing is made for such a town");
        PetPoolConfig.Allowed = true;
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 2 wild-horse@2 in game minute 2: it is in the world; participants Tarpan");
        Require(PetPoolManager.Pool.Count == 1, "the horse belongs to the pool");
    }

    // The chance is the game's own again as soon as the Sim is done, and a
    // home without a laboratory gets one.
    private static void VerifyAccident()
    {
        GameUtils.Packs.Add(ProductVersion.EP7);
        Queries.Objects.Clear();
        object events = Request("accident:chemistry,accident:chemistry@2");
        ada.LotHome.Mailbox = new Mailbox(90) { Position = new Vector3 { x = 9 } };
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 accident:chemistry in game minute 1: Ada Lane 0x0000000000000001 runs DiscoverPotion");
        Require(Sims3.Gameplay.GlobalFunctions.Made == "319E4F1D:38000000:98A49D at 9 in room 0", "the catalog's laboratory");
        Require(ChemistryLab.Chance == 1000, "the potion fails for certain");
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Logged("EVENT_REFUSED 2 accident:chemistry@2 the accident before it has not ended"),
            "a second accident does not take the forced chance for the game's own");
        ada.InteractionQueue.InteractionList.Clear();
        Observe(events, 3);
        Require(ChemistryLab.Chance == 2 && Logged("EVENT_END 1 "), "the tuning of the game is back");
        Queries.Objects.Clear();
    }

    private static void VerifyAnotherDeath()
    {
        object events = Request("death-other:old-age,death-other:old-age@2");
        var lot = ada.LotCurrent = ada.LotHome;
        var guest = new Sim("Bo Guest", 2) { LotHome = new Lot(8), LotCurrent = lot };
        LotManager.Actors.Add(new Sim("Far Away", 3) { LotHome = new Lot(8), LotCurrent = new Lot(8) });
        LotManager.Actors.Add(guest);
        Observe(events, 1);
        Simulator.RunTasks();
        Require(ada.Killed == null && guest.Killed == "OldAge", "the selected Sim lives on");
        RequireOnly("EVENT_START 1 death-other:old-age in game minute 1: alive, KillSim is not in the queue; participants Bo Guest");
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Logged("EVENT_REFUSED 2 death-other:old-age@2 nobody else on the home lot can be killed now"),
            "one Sim dies once");
    }

    private static void VerifyExplosion()
    {
        object events = Request("explosion:shower");
        var shower = new Shower();
        Queries.Objects.Clear();
        Queries.Objects.AddRange(new object[] { new Chair(), shower });
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 explosion:shower in game minute 1: Shower 0x000000000000002A is about to explode");
        shower.HasBeenDestroyed = true;
        Observe(events, 2);
        Require(Logged("EVENT_END 1 explosion:shower after 1 game minutes: Shower 0x000000000000002A is blown up"),
            "the end of the object is the end of the event");
        Queries.Objects.Clear();
    }

    // The service of the time traveler answers to a portal only.
    private static void VerifyTimeTraveler()
    {
        GameUtils.Packs.Add(ProductVersion.EP11);
        Queries.Objects.Clear();
        object events = Request("service:Maid,time-traveler@2,time-portal@3");
        ada.LotHome.Mailbox = new Mailbox(90) { Position = new Vector3 { x = 9 } };
        Service.Add("Maid").Deaf = true;
        Observe(events, 1);
        Simulator.RunTasks();
        Require(Logged("EVENT_END 1 service:Maid after 0 game minutes: the game took or kept no request for Maid"),
            "no state without an end");
        Log.Clear();
        Observe(events, 2);
        Simulator.RunTasks();
        Require(Sims3.Gameplay.GlobalFunctions.Made == "portal at 9 in room 0", "the game's portal at the mailbox");
        RequireOnly("EVENT_START 2 time-traveler@2 in game minute 2: Ada Lane 0x0000000000000001 opens the portal");
        var visit = new TimeTravelerSituation(null, ada.LotHome);
        ada.InteractionQueue.InteractionList.Clear();
        Observe(events, 3);
        Simulator.RunTasks();
        Require(Logged("EVENT_STATE 2 time-traveler@2 TimeTravelerSituation"), "the traveler is here");
        Require(Logged("EVENT_REFUSED 3 time-portal@3 the home lot has a time portal"), "one portal is enough");
        Sims3.Gameplay.Autonomy.Situation.sAllSituations.Remove(visit);
        Observe(events, 4);
        Require(Logged("EVENT_END 2 time-traveler@2 after 2 game minutes"), "the end of the visit");
        Queries.Objects.Clear();

        events = Request("time-portal,time-traveler@2");
        ada.LotHome.Mailbox = new Mailbox(90) { Position = new Vector3 { x = 9 } };
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 time-portal the game does not let the first portal come yet");
        Observe(events, 2);
        Simulator.RunTasks();
        Log.Clear();
        ada.InteractionQueue.InteractionList.Clear();
        Observe(events, 3);
        Require(Logged("EVENT_END 2 time-traveler@2 after 1 game minutes: nobody came"), "a portal that did not open");
        Queries.Objects.Clear();
    }

    private static void VerifyTemperature()
    {
        object events = Request("temperature:heat,temperature:cold@2");
        ada.IsOutside = false;
        Observe(events, 1);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 temperature:heat no Sim of the household is outside; needs EP8");
        ada.IsOutside = true;
        Observe(events, 2);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 2 temperature:cold@2 in game minute 2: the Sim is at -90 of 100; participants Ada Lane");
        Require(Sims3.Gameplay.Seasons.SeasonsManager.Override == 0, "a frost");
        Sims3.Gameplay.Utilities.SimClock.Time.Ticks += 360;
        Observe(events, 3);
        Require(Logged("EVENT_END 2 ") && Sims3.Gameplay.Seasons.SeasonsManager.Override == null,
            "the town has its own temperature again");
        Sims3.Gameplay.Utilities.SimClock.Time.Ticks = 0;
    }

    // The game's clock stands in the editor: each frame shows the same minute.
    private static void VerifyEditor()
    {
        object events = Request("cas:edit-30");
        double seconds = 100;
        SetRealTime(() => seconds);
        Observe(events, 1);
        Require(GameStates.Next == InWorldState.SubState.None, "no game call outside a script task");
        Simulator.RunTasks();
        Require(CASLogic.Single.Loaded == "Ada Lane Everyday 0" && CASLogic.Single.UseTempSimDesc
            && GameStates.Next == InWorldState.SubState.CASFullMode, "load the Sim as the cheat does");
        RequireOnly("EVENT_START 1 cas:edit-30 in game minute 1: the game goes to CASFullMode");

        GameStates.Sub = null;
        Observe(events, 1);
        Require(Log.Count == 0, "wait between the states");
        GameStates.Enter(InWorldState.SubState.CASFullMode);
        LoadScreen.Shown = true;
        Observe(events, 1);
        RequireOnly("EVENT_STATE 1 cas:edit-30 CASFullMode is loading");
        CASController.Singleton.SetCurrentState(new CASState { mTopState = CASTopState.CreateASim });
        seconds = 500;
        Observe(events, 1);
        Require(Log.Count == 0, "the time to load is no stay");
        LoadScreen.Shown = false;
        Observe(events, 1);
        RequireOnly("EVENT_STATE 1 cas:edit-30 CASFullMode is open");
        seconds = 529.5;
        Observe(events, 1);
        CASLogic.Single.Busy = true;
        seconds = 530;
        Observe(events, 1);
        Require(Log.Count == 0 && Simulator.Tasks.Count == 0, "stay for the time, and while the model is built");
        CASLogic.Single.Busy = false;
        Observe(events, 1);
        Observe(events, 1);
        Require(Simulator.Tasks.Count == 1, "ask once");
        RequireOnly("EVENT_STATE 1 cas:edit-30 CASFullMode is asked to close");
        Simulator.RunTasks();
        Require(CASLogic.Single.Dropped && !CASController.Singleton.Camera
            && CASController.Singleton.CurrentState.mTopState == CASTopState.None, "close as the close button does");
        GameStates.Enter(InWorldState.SubState.LiveMode);
        Observe(events, 1);
        Require(Gameflow.Locked, "the screen of the game unlocks the speed");
        Require(Sims3.Gameplay.UI.Responder.Instance.Hud.Changed.Count == 0, "the cheat takes no new portraits");
        RequireOnly("EVENT_END 1 cas:edit-30 after 0 game minutes: the game is in LiveMode again");

        // Without dialogs that screen does not open. The player closes this one.
        events = Request("cas:mirror");
        ModalDialog.EnableModalDialogs = false;
        Observe(events, 1);
        Simulator.RunTasks();
        GameStates.Enter(InWorldState.SubState.CASMirrorMode);
        CASController.Singleton.SetCurrentState(new CASState { mTopState = CASTopState.CreateASim });
        Observe(events, 1);
        seconds = 90000;
        Observe(events, 1);
        Require(Simulator.Tasks.Count == 0 && Logged("EVENT_START"), "no time to leave was asked for");
        GameStates.Enter(InWorldState.SubState.LiveMode);
        Log.Clear();
        Observe(events, 1);
        Observe(events, 1);
        Require(Gameflow.Locked && Simulator.Tasks.Count == 1, "unlock once, in a script task");
        RequireOnly("EVENT_STATE 1 cas:mirror the game is in LiveMode again and its speed is locked");
        Simulator.RunTasks();
        Require(!Gameflow.Locked, "the speed is free");
        Observe(events, 1);
        RequireOnly("EVENT_END 1 cas:mirror after 0 game minutes: the game is in LiveMode again");
        VerifyPortraitsAfter("mirror", InWorldState.SubState.CASMirrorMode);
        VerifyPortraitsAfter("dresser", InWorldState.SubState.CASDresserMode);
    }

    // Both pieces of furniture end with this call. Without it the interface
    // keeps the portraits of the old look.
    private static void VerifyPortraitsAfter(string kind, InWorldState.SubState editor)
    {
        object events = Request("cas:" + kind);
        Observe(events, 1);
        Simulator.RunTasks();
        GameStates.Enter(editor);
        Observe(events, 1);
        PlumbBob.SelectedActor = null;
        GameStates.Enter(InWorldState.SubState.LiveMode);
        Log.Clear();
        Observe(events, 1);
        Observe(events, 1);
        Require(Sims3.Gameplay.UI.Responder.Instance.Hud.Changed.Count == 0 && Simulator.Tasks.Count == 1, "once, in a script task");
        Simulator.RunTasks();
        Require(Sims3.Gameplay.UI.Responder.Instance.Hud.Changed.Count == 1
            && Sims3.Gameplay.UI.Responder.Instance.Hud.Changed[0].Equals(ada.ObjectId), "the portraits of the edited Sim");
        RequireOnly("EVENT_STATE 1 cas:" + kind + " the game is in LiveMode again and its portraits are taken anew");
        Observe(events, 1);
        RequireOnly("EVENT_END 1 cas:" + kind + " after 0 game minutes: the game is in LiveMode again");
    }

    // The clock stands in the choice, so the event follows the menu.
    private static void VerifyHouseholdChoice()
    {
        var family = new Household { Name = "Bell Family" };
        home = null;
        object events = Request("household:bell-family", false);
        LotManager.AllLots.Clear();
        LotManager.AllLots.Add(new Lot(3));
        LotManager.AllLots.Add(new Lot(4) { Household = new Household { Name = "Locked" } });
        LotManager.AllLots.Add(new Lot(5) { Household = family });
        PlayFlowModel.Singleton = new PlayFlowModel { Offered = 5 };
        PlayFlowController.Singleton = null;
        Observe(events, 0);
        GameStates.Enter(InWorldState.SubState.PlayFlow);
        Observe(events, 0);
        var choice = PlayFlowController.Singleton = new PlayFlowController();
        Observe(events, 0);
        Require(Simulator.Tasks.Count == 0 && Log.Count == 0, "wait for the menu");
        choice.ActivateFlow(choice.MenuFlow);
        Observe(events, 0);
        Simulator.RunTasks();
        Require(PlayFlowModel.Singleton.SelectedLotId == 5, "select the house on the map");
        RequireOnly("EVENT_START 1 household:bell-family in game minute 0: household Bell Family on lot 0000000000000005 is selected");
        var flow = (PlayFlowInWorldFlow)choice.InWorldFlow;
        Observe(events, 0);
        Simulator.RunTasks();
        Require(flow.Accepted == 5 && choice.Played == 0, "accept the card once, and wait for its picture");
        choice.IsHouseholdZooping = false;
        Observe(events, 0);
        Simulator.RunTasks();
        Observe(events, 0);
        Require(choice.Played == 1 && Simulator.Tasks.Count == 0, "press play once");
        Household.ActiveHousehold = family;
        GameStates.Enter(InWorldState.SubState.LiveMode);
        Log.Clear();
        Observe(events, 0);
        RequireOnly("EVENT_END 1 household:bell-family after 0 game minutes: household Bell Family on lot 0000000000000005 is played");

        events = Request("household:nobody", false);
        GameStates.Enter(InWorldState.SubState.PlayFlow);
        choice.ActivateFlow(choice.MenuFlow);
        Observe(events, 0);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 household:nobody 'nobody' is unknown; offered are Bell-Family 0000000000000005");

        // In a new game the family of the other events is the played one.
        events = Request("household", false);
        Observe(events, 50);
        Stop(events);
        RequireOnly("EVENT_OPEN 1 household the game was not ready for it");
        Household.ActiveHousehold = null;
        LotManager.AllLots.Clear();
    }

    private static void VerifyMoveIn()
    {
        home = null;
        var town = new Lot(9) { IsWorldLot = true };
        var ground = new Lot(3) { Bare = true };
        var taken = new Lot(4) { Household = new Household { Name = "Owners" } };
        var dear = new Lot(5) { Cost = 30000 };
        var house = new Lot(6) { Cost = 9000 };
        LotManager.AllLots.Clear();
        LotManager.AllLots.AddRange(new[] { town, ground, taken, dear, house });
        World.Bare = id => LotManager.AllLots.Exists(lot => lot.LotId == id && lot.Bare);
        var bin = BinModel.Singleton;
        bin.ExportBinContents.Clear();
        bin.ExportBinContents.Add(new SavedFamily { HouseholdName = "With House", LotId = 7, HouseholdFunds = 1 });
        bin.ExportBinContents.Add(new SavedFamily { HouseholdName = "Goth", LotId = ulong.MaxValue, HouseholdFunds = 20000 });
        object events = Request("move-in:goth", false);
        PlayFlowModel.Singleton = new PlayFlowModel();
        var choice = PlayFlowController.Singleton = new PlayFlowController();
        GameStates.Enter(InWorldState.SubState.PlayFlow);
        choice.ActivateFlow(choice.MenuFlow);
        Observe(events, 0);
        Simulator.RunTasks();
        RequireOnly("EVENT_START 1 move-in:goth in game minute 0: library household Goth on lot 0000000000000006 is asked to play");
        Require(((PlayFlowImportFlow)choice.ImportFlow).Accepted == "Goth", "accept the card of the family");
        var chair = new GameObject(21);
        var lamp = new GameObject(22);
        Queries.Objects.Clear();
        Queries.Objects.AddRange(new object[] { chair, lamp, new GameObject(23) { Stays = true }, ada });
        Observe(events, 0);
        Simulator.RunTasks();
        Require(PlayFlowModel.Singleton.Bought == "Goth 6 False", "buy the house once, unfurnished");
        Require(Queries.AskedLot == 6, "look at the furniture of the bought house");
        chair.HasBeenDestroyed = true;
        Household.ActiveHousehold = new Household { Name = "Another" };
        GameStates.Enter(InWorldState.SubState.LiveMode);
        Log.Clear();
        Observe(events, 0);
        RequireOnly("EVENT_STATE 1 move-in:goth library household Goth on lot 0000000000000006: the game is in LiveMode");
        house.Household = Household.ActiveHousehold;
        Observe(events, 0);
        RequireOnly("EVENT_END 1 move-in:goth after 0 game minutes: library household Goth on lot 0000000000000006 is played, "
            + "1 of 2 pieces of furniture are gone, left GameObject 0x0000000000000016");
        Queries.Objects.Clear();

        house.Household = null;
        house.Cost = 20001;
        events = Request("move-in", false);
        GameStates.Enter(InWorldState.SubState.PlayFlow);
        choice.ActivateFlow(choice.MenuFlow);
        Observe(events, 0);
        Simulator.RunTasks();
        RequireOnly("EVENT_REFUSED 1 move-in no empty house costs 20000 or less");
        Household.ActiveHousehold = null;
        LotManager.AllLots.Clear();
    }

    private static void VerifyEditorRefusals()
    {
        foreach (string argument in new[] { "swim", "edit-", "edit-0", "edit--5", "new-x" })
            RefusedEditor(argument, "'" + argument + "' is unknown; known are edit, new, dresser, mirror", null);
        RefusedEditor("edit", "the game is in BuyMode", () => GameStates.Enter(InWorldState.SubState.BuyMode));
        RefusedEditor("edit", "Ada Lane 0x0000000000000001 is a baby", () => ada.SimDescription.Baby = true);
        RefusedEditor("edit", "Ada Lane 0x0000000000000001 is pregnant", () => ada.SimDescription.IsPregnant = true);
        RefusedEditor("edit", "Ada Lane 0x0000000000000001 is a bot", () => ada.SimDescription.IsEP11Bot = true);
        RefusedEditor("edit", "Ada Lane 0x0000000000000001 wears Career",
            () => ada.CurrentOutfitCategory = OutfitCategories.Career);
        RefusedEditor("dresser", "Ada Lane 0x0000000000000001 is an animal", () => ada.SimDescription.IsHuman = false);
        RefusedEditor("new", "the game did not go to CASFullMode", () => GameStates.Quitting = true);

        object events = Request("cas:new");
        Observe(events, 1);
        Simulator.RunTasks();
        Require(CASLogic.Single.Loaded == null && Logged("EVENT_START"), "a new Sim needs no loaded one");
    }

    private static void RefusedEditor(string argument, string reason, Action prepare)
    {
        object events = Request("cas:" + argument);
        if (prepare != null)
            prepare();
        Observe(events, 1);
        Simulator.RunTasks();
        Require(CASLogic.Single.Loaded == null && GameStates.Next == InWorldState.SubState.None, "nothing is begun");
        RequireOnly("EVENT_REFUSED 1 cas:" + argument + " " + reason);
    }

    private static void SetRealTime(Func<double> seconds)
    {
        typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveEventTable", true).GetField("realSeconds", Any)
            .SetValue(null, seconds);
    }

    private static void VerifyTable()
    {
        var table = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveEventTable", true);
        var sections = new HashSet<int>();
        var names = new HashSet<string>();
        foreach (object entry in (Array)table.GetField("Entries", Any).GetValue(null))
        {
            Func<string, object> field = name => entry.GetType().GetField(name, Any).GetValue(entry);
            string known = (string)field("Name");
            Require(names.Add(known) && Regex.IsMatch(known, "^[a-z]+(-[a-z]+)*$"), "one plain name: " + known);
            Require(!string.IsNullOrEmpty((string)field("Needs")) && field("Start") != null, known + " says what it needs");
            sections.Add((int)field("Section"));
        }
        for (int section = 1; section <= 13; section++)
            Require(sections.Contains(section), "an event of section " + section);
        Require(sections.Count == 13, "no other section");
    }

    private static void VerifyInstalledMembers(string directory)
    {
        var assemblies = new List<Assembly>();
        AppDomain.CurrentDomain.AssemblyResolve += (sender, wanted) =>
        {
            string name = new AssemblyName(wanted.Name).Name, file = System.IO.Path.Combine(directory, name + ".dll");
            return assemblies.Find(assembly => assembly.GetName().Name == name)
                ?? (System.IO.File.Exists(file) ? Assembly.LoadFrom(file) : null);
        };
        // As the game loads them: the queue of its alarms comes from this library.
        var images = Array.ConvertAll(
            new[] { "ScriptCore", "SimIFace", "UI", "Sims3GameplaySystems", "Sims3GameplayObjects" },
            name => System.IO.File.ReadAllBytes(System.IO.Path.Combine(directory, name + ".dll")));
        Array.ForEach(images, image => AssemblyRewriter.RegisterDependency(image));
        foreach (byte[] image in images)
            assemblies.Add(Assembly.Load(AssemblyRewriter.Rewrite(image)));
        var compat = typeof(BootTrace).Assembly;
        foreach (string name in new[] { "LiveGame", "LiveEventSteps", "LiveEventTable", "LiveEventWorld", "LiveEventSea", "LiveEventHousehold" })
            RuntimeHelpers.RunClassConstructor(compat.GetType("OpenHood.Compat." + name, true).TypeHandle);
        object game = Activator.CreateInstance(compat.GetType("OpenHood.Compat.LiveGame", true), Any, null,
            new object[] { assemblies.ToArray(), null }, null);
        var type = compat.GetType("OpenHood.Compat.LiveMember", true);
        var missing = new List<string>();
        int found = 0;
        foreach (object member in (System.Collections.IEnumerable)type.GetField("Declared", Any).GetValue(null))
            try
            {
                type.GetMethod("Find", Any).Invoke(member, new[] { game });
                found++;
            }
            catch (TargetInvocationException error)
            {
                missing.Add(member + ": " + error.InnerException.Message);
            }

        // The types and constants the events name in their code.
        var resolve = game.GetType().GetMethod("Type", Any);
        foreach (string name in new[]
        {
            "Abstracts.GameObject", "Abstracts.ObjectSpawner", "Actors.Sim+GetStruckByLightning", "Core.VisitLot",
            "Interactions.IImmediateInteraction", "Objects.Fire", "Objects.MarineLife.Shark",
            "Objects.Miscellaneous.Meteor", "Objects.Miscellaneous.MeteorShower", "Objects.Urnstone",
            "Objects.Vehicles.Boat", "Objects.Vehicles.BoatTaxi", "Objects.Vehicles.CarUFO", "PetSystems.StrayGoToLot",
            "Services.ServiceSituation",
            "Autonomy.Situation", "Situations.HouseParty", "Situations.JuiceKeggerParty",
            "Situations.PoliceBreakJuiceKeggerPartySituation", "Situations.SimArrestSituation", "Roles.RolePaparazzi+FollowCelebrity", "Situations.AlienAbductionSituation", "Situations.AlienSituation", "Situations.BarBrawlSituation",
            "Situations.ImprovedProtestSituation", "Situations.NpcParty", "Situations.ParentsLeavingTownSituation",
            "Situations.TrickOrTreatSituation", "Situations.UFOInvasionSituation", "Situations.WelcomeWagonSituation",
            "ProductVersion/EP1 EP2 EP3 EP4 EP5 EP6 EP7 EP8 EP9 EP10 EP11", "Weather/Rain", "Season/Summer",
            "GameObjectHitType/Terrain", "Utilities.TimeUnit/Hours Minutes", "OutfitCategories/Everyday",
            "Situations.Party+PartyType/NpcParty", "Careers.OccupationNames/Business", "Interactions.InteractionPriorityLevel/UserDirected High",
            "Core.Terrain+TeleportMeHere", "Interfaces.IMagicGnomeEvil", "Objects.MarineLife.Shark", "Scuba.ScubaDiving",
            "Skills.SkillNames/ScubaDiving", "FindGoodLocationBooleans/AllowOnSlopes AllowInSea",
            "Objects.HobbiesSkills.ChemistryLab+DiscoverPotion", "Objects.HobbiesSkills.Inventing.InventionWorkbench+Invent",
            "Objects.Miscellaneous.TimePortal", "Services.TimeTravelerSituation", "PrecipitationIntensity/Light Moderate Heavy", "Weather/Snow RevivingSprinkle",
            "Seasons.SeasonsDebugFlag/TemperatureOverride", "Autonomy.CommodityKind/Temperature", "Roles.Role+RoleType/Deer Raccoon Tourist Paparazzi",
            "Skills.IsDetonatableResult/CanDetonate", "Controller.LongTermRelationshipTypes/Enemy",
            "ActorSystems.BuffNames/Frostbitten Sunburnt Suntanned OnFire",
            "PetSystems.PetPoolType/StrayCat StrayDog WildHorse Unicorn NPCDeer NPCRaccoon", "ActorSystems.Origin/None",
            "ActorSystems.BuffNames/Germy", "Services.ServiceType/Burglar Repoman FakeMetaAutonomy Magician", "Opportunities.OpportunityNames",
            "CAS.SimDescription+DeathType/None MummyCurse Meteor Thirst HauntingCurse Transmuted JellyBeanDeath Freeze Robot "
                + "BluntForceTrauma Ranting Shark ScubaDrown MermaidDehydrated HumanStatue WateryGrave InvisibleSim FutureUrnstoneHologram "
                + "Jetpack Causality Electrocution PetOldAgeGood"
        })
            try
            {
                var parts = name.Split('/');
                var named = (Type)resolve.Invoke(game, new object[] { parts[0] });
                if (parts.Length == 2)
                    foreach (string value in parts[1].Split(' '))
                        if (!Enum.IsDefined(named, value))
                            missing.Add(parts[0] + " has no " + value);
            }
            catch (TargetInvocationException error)
            {
                missing.Add(error.InnerException.Message);
            }
        Require(missing.Count == 0, "in the installed assemblies:\n" + string.Join("\n", missing.ToArray()));
        Console.WriteLine("verified " + found + " members of the events in the installed assemblies");
    }

    private static object Request(string value, bool family = true)
    {
        Log.Clear();
        Simulator.Tasks.Clear();
        Simulator.Dropped = 0;
        Service.AllServices.Clear();
        GameStates.Reset();
        if (family)
        {
            home = new Household();
            ada = new Sim("Ada Lane", 1) { Household = home, LotHome = new Lot(7) };
            home.AllActors.Add(ada);
            LotManager.Actors.Clear();
            LotManager.Actors.Add(ada);
            PlumbBob.SelectedActor = ada;
        }
        return Activator.CreateInstance(typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveEvents", true), Any, null,
            new object[]
            {
                new[] { typeof(LiveEventsTests).Assembly }, home, value, Minute, new Action<string>(Log.Add)
            }, null);
    }

    private static ulong Focus(object events)
    {
        return (ulong)events.GetType().GetProperty("Focus", Any).GetValue(events, null);
    }

    private static void Observe(object events, long minute)
    {
        events.GetType().GetMethod("Observe", Any).Invoke(events, new object[] { minute * Minute });
    }

    private static void Stop(object events)
    {
        events.GetType().GetMethod("Stop", Any).Invoke(events, null);
    }

    private static bool Logged(string text)
    {
        return Log.Exists(line => line.StartsWith(Start + text));
    }

    private static void RequireOnly(string text)
    {
        Require(Log.Count == 1 && Logged(text), "expected only: " + text);
        Log.Clear();
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException("Live events check failed: " + message + "\n" + string.Join("\n", Log));
    }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        private readonly ulong mValue;
        public ObjectGuid(ulong value) { mValue = value; }
        public override string ToString() { return mValue.ToString(); }
    }

    public struct Vector3
    {
        public float x;
        public override string ToString() { return x.ToString(); }
    }

    public enum ProductVersion { EP2, EP3, EP5, EP7, EP8, EP9, EP11 }
    public enum Weather { Sunny, Rain, Snow, RevivingSprinkle }
    public enum PrecipitationIntensity { None, Light, Moderate, Heavy }
    public enum WorldType { Base }
    public enum WorldName { AuroraSkies }

    public struct ResourceKey
    {
        public readonly string Text;
        public ResourceKey(ulong instance, uint type, uint group)
        {
            Text = type.ToString("X") + ":" + group.ToString("X") + ":" + instance.ToString("X");
        }
    }

    public static class GameUtils
    {
        public static readonly HashSet<ProductVersion> Packs = new HashSet<ProductVersion>();
        public static bool IsInstalled(ProductVersion pack) { return Packs.Contains(pack); }
        public static WorldType GetCurrentWorldType() { return WorldType.Base; }
        public static WorldName GetCurrentWorld() { return WorldName.AuroraSkies; }
    }

    public static class Queries
    {
        public static readonly List<object> Objects = new List<object>();
        public static ulong AskedLot;
        public static object[] GetObjects(Type type) { return Objects.FindAll(type.IsInstanceOfType).ToArray(); }

        public static object[] GetObjects(Type type, ulong lot)
        {
            AskedLot = lot;
            return GetObjects(type);
        }
    }

    public static class Simulator
    {
        public static readonly List<object> Tasks = new List<object>();
        public static bool Refuse;
        public static int Dropped;

        public static ulong AddObject(object task)
        {
            if (Refuse)
                throw new InvalidOperationException("no task");
            Tasks.Add(task);
            return 1;
        }

        // The game's task ends an exception without a word.
        public static void RunTasks()
        {
            // A task may add another one.
            var due = Tasks.ToArray();
            Tasks.Clear();
            foreach (Sims3.Gameplay.OneShotFunctionTask task in due)
                try { task.Function(); }
                catch (Exception) { Dropped++; }
        }
    }
}

namespace Sims3.SimIFace.CAS
{
    public enum OutfitCategories { Everyday, Career }
}

namespace Sims3.UI
{
    public delegate string GreyedOutTooltipCallback();

    public static class ModalDialog
    {
        public static bool EnableModalDialogs { get; set; }
    }
}

namespace Sims3.UI.CAS
{
    public enum CASTopState { None, CreateASim }

    public struct CASState
    {
        public static readonly CASState None = new CASState();
        public CASTopState mTopState;
    }

    public static class LoadScreen
    {
        public static bool Shown;
        public static bool Loading() { return Shown; }
    }

    public sealed class CASController
    {
        public static CASController Singleton { get; set; }
        public bool Camera = true;
        public CASState CurrentState { get; private set; }
        internal bool SetCurrentState(CASState state) { CurrentState = state; return true; }
        public void AllowCameraMovement(bool allow) { Camera = allow; }
    }
}

namespace Sims3.SimIFace
{
    public struct Vector2 { }

    public static class World
    {
        public static Predicate<ulong> Bare;
        public static bool LotIsEmpty(ulong lot) { return Bare(lot); }

        public struct FindGoodLocationParams
        {
            public readonly Vector3 Start;
            public int RequiredRoomID;
            public FindGoodLocationParams(Vector3 start) { Start = start; RequiredRoomID = -1; }
        }
    }
}

namespace Sims3.UI.GameEntry
{
    public enum MaptagTypes : ulong { None, AvailableHousehold = 128 }
    public enum LotValidity { Invalid, Unavailable, Valid }
    public sealed class UIBinInfo { public ulong LotId; }

    public interface IExportBinContents
    {
        ulong LotId { get; }
        string HouseholdName { get; }
        int HouseholdFunds { get; }
        bool HasHumanSims();
    }

    public sealed class PlayFlowController
    {
        public interface IFlow { }
        public enum NavigationType { Next, Play }
        private sealed class Menu : IFlow { }

        private readonly IFlow menu = new Menu(), town = new PlayFlowInWorldFlow(), library = new PlayFlowImportFlow();
        private IFlow mCurrentFlow;
        public int Played;
        public static PlayFlowController Singleton { get; set; }
        public IFlow MenuFlow { get { return menu; } }
        public IFlow InWorldFlow { get { return town; } }
        public IFlow ImportFlow { get { return library; } }
        public bool IsHouseholdZooping { get; set; }
        public void ActivateFlow(IFlow flow) { mCurrentFlow = flow; }
        private void MaptagSelected(ulong lot, MaptagTypes type, Vector2 mouse)
        {
            if (mCurrentFlow == town && type == MaptagTypes.AvailableHousehold)
                PlayFlowModel.Singleton.SelectedLotId = lot;
        }
        public void OnNavigation(NavigationType type) { Played += type == NavigationType.Play ? 1 : 0; }
    }

    internal sealed class PlayFlowImportFlow : PlayFlowController.IFlow
    {
        public string Accepted;
        public void HouseholdSelectApproved(IExportBinContents family) { Accepted += family.HouseholdName; }
    }

    internal sealed class PlayFlowInWorldFlow : PlayFlowController.IFlow
    {
        private enum Substate { WelcomeState, ChosenState }
        private Substate mCurrSubState;
        public ulong Accepted;
        public void HouseholdSelectApproved(UIBinInfo card)
        {
            Accepted += card.LotId;
            mCurrSubState = Substate.ChosenState;
            PlayFlowController.Singleton.IsHouseholdZooping = true;
        }
        public override string ToString() { return mCurrSubState.ToString(); }
    }
}

namespace Sims3.Gameplay
{
    public delegate void Function();

    public sealed class PlayFlowModel
    {
        public static PlayFlowModel Singleton { get; set; }
        public ulong Offered;
        public ulong SelectedLotId { get; set; }
        public string Bought;
        public void PlayBinHousehold(IExportBinContents family, ulong lot, bool furnished)
        {
            Bought += family.HouseholdName + " " + lot + " " + furnished;
        }
        public LotValidity GetLotValidity(ulong lot) { return lot == Offered ? LotValidity.Valid : LotValidity.Unavailable; }
    }

    public sealed class SavedFamily : IExportBinContents
    {
        public ulong LotId { get; set; }
        public string HouseholdName { get; set; }
        public int HouseholdFunds { get; set; }
        public bool HasHumanSims() { return true; }
    }

    public sealed class BinModel
    {
        private readonly List<IExportBinContents> families = new List<IExportBinContents>();
        public List<IExportBinContents> ExportBinContents { get { return families; } }
        public static readonly BinModel Singleton = new BinModel();
        public UIBinInfo GetLotInfo(ulong lot) { return new UIBinInfo { LotId = lot }; }
    }

    public static class InWorldState
    {
        public enum SubState { LiveMode, BuyMode, CASFullMode, CASDresserMode, CASMirrorMode, PlayFlow, None }
    }

    public sealed class InWorldSubState
    {
        public int StateId { get; set; }
    }

    public static class Gameflow
    {
        public static bool Locked;
        public static void UnlockGameSpeed() { Locked = false; }
    }

    public static class GameStates
    {
        public static InWorldSubState Sub;
        public static InWorldState.SubState Next;
        public static bool Quitting;
        public static InWorldState.SubState NextInWorldStateId { get { return Next; } }
        public static InWorldSubState GetInWorldSubState() { return Sub; }
        public static void TransitionToCASMode() { Go(InWorldState.SubState.CASFullMode); }
        public static void TransitionToCASDresserMode() { Go(InWorldState.SubState.CASDresserMode); }
        public static void TransitionToCASMirrorMode() { Go(InWorldState.SubState.CASMirrorMode); }

        private static void Go(InWorldState.SubState state)
        {
            if (!Quitting)
                Next = state;
        }

        public static void Enter(InWorldState.SubState state)
        {
            Sub = new InWorldSubState { StateId = (int)state };
            Next = InWorldState.SubState.None;
            Gameflow.Locked |= state != InWorldState.SubState.LiveMode;
        }

        public static void Reset()
        {
            Enter(InWorldState.SubState.LiveMode);
            Quitting = false;
            Gameflow.Locked = false;
            LoadScreen.Shown = false;
            ModalDialog.EnableModalDialogs = true;
            CASController.Singleton = new CASController();
            CASLogic.Single = new CASLogic();
            Sims3.Gameplay.UI.Responder.Instance.Hud.Changed.Clear();
        }
    }

    public sealed class OneShotFunctionTask
    {
        public OneShotFunctionTask(Function function) { Function = function; }
        public Function Function { get; private set; }
    }
}

namespace Sims3.Gameplay.UI
{
    public interface IHudModel { }

    public sealed class HudModel : IHudModel
    {
        public readonly List<ObjectGuid> Changed = new List<ObjectGuid>();
        public void NotifySimChanged(ObjectGuid sim) { Changed.Add(sim); }
    }

    public sealed class Responder
    {
        public static readonly Responder Instance = new Responder();
        internal readonly HudModel Hud = new HudModel();
        public IHudModel HudModel { get { return Hud; } }
    }
}

namespace Sims3.Gameplay.Interfaces
{
    public interface IGameObject { }
    public interface IActor { }
}

namespace Sims3.Gameplay.Abstracts
{
    public class ScriptObject
    {
        public virtual bool HasBeenDestroyed { get; set; }
    }

    public class GameObject : ScriptObject, Interfaces.IGameObject
    {
        public GameObject(ulong id) { ObjectId = new ObjectGuid(id); }
        public ObjectGuid ObjectId { get; private set; }
        public bool Stays;
        public bool StaysAfterEvict() { return Stays; }
        public Vector3 Position { get; set; }
        public bool IsOutside { get; set; }
        public bool Charred { get; set; }
        public Core.Lot LotCurrent { get; set; }
        public void AddToWorld() { }
        public readonly ObjectComponents.RepairableComponent Repairable = new ObjectComponents.RepairableComponent();
    }
}

namespace Sims3.Gameplay.ObjectComponents
{
    public sealed class RepairableComponent
    {
        public bool Broken, Scratch;
        public bool CanBeRepairedByHandyman() { return !Scratch; }

        public sealed class DEBUG_ForceBreak : Interactions.InteractionInstance, Interactions.IImmediateInteraction
        {
            public static readonly Interactions.InteractionDefinition Singleton = new Definition();

            private sealed class Definition : Interactions.InteractionDefinition
            {
                public Interactions.InteractionTestResult Test(ref Interactions.InteractionInstanceParameters parameters,
                    ref Sims3.UI.GreyedOutTooltipCallback tooltip)
                {
                    return Interactions.InteractionTestResult.Pass;
                }

                public Interactions.InteractionInstance CreateInstanceFromParameters(
                    ref Interactions.InteractionInstanceParameters parameters)
                {
                    var target = (Abstracts.GameObject)parameters.Pair.Target;
                    return new DEBUG_ForceBreak { Body = () => target.Repairable.Broken = true };
                }
            }
        }
    }
}

namespace Sims3.Gameplay.Objects.Miscellaneous
{
    public sealed class Meteor : Abstracts.GameObject
    {
        public static float Last;
        public static bool Refuse;
        private Meteor() : base(30) { }

        public static void TriggerMeteorEvent(Vector3 pos)
        {
            Last = pos.x;
            if (!Refuse)
                Queries.Objects.Add(new Meteor());
        }
    }

    public sealed class MeteorShower : Abstracts.GameObject
    {
        private MeteorShower() : base(31) { }

        public static void TriggerMeteorShowerEvent(Vector3 pos)
        {
            Meteor.Last = pos.x;
            if (!Meteor.Refuse)
                Queries.Objects.Add(new MeteorShower());
        }
    }
}

namespace Sims3.Gameplay.CAS
{
    public enum CASAgeGenderFlags { Teen, Adult }

    public sealed class CASLogic
    {
        public static CASLogic Single;
        public string Loaded;
        public bool Busy;
        public bool Dropped;
        public bool UseTempSimDesc { get; set; }
        public static CASLogic GetSingleton() { return Single; }
        public bool IsProcessing() { return Busy; }
        public void RequestClearChangeReport() { Dropped = true; }

        public void LoadSim(SimDescription sim, OutfitCategories category, int index)
        {
            Loaded = sim.FullName + " " + category + " " + index;
        }
    }

    public sealed class SimDescription
    {
        public enum DeathType { None, OldAge, Thirst }
        public string FullName { get; set; }
        public CASAgeGenderFlags Age { get; set; }
        public DeathType DeathStyle { get; set; }
        public bool IsDead { get { return DeathStyle != DeathType.None; } }
        public bool IsHuman = true;
        public bool IsEP11Bot;
        public bool YoungAdultOrAbove = true;
        public bool Baby;
        public readonly CelebritySystem.CelebrityManager CelebrityManager = new CelebritySystem.CelebrityManager();
        public bool IsPregnant;
        public bool IsVisuallyPregnant;
        public bool IsGhost { get { return false; } }
        public bool IsVampire { get { return false; } }
        public Sim CreatedSim { get; set; }

        public static SimDescription Find(ulong id)
        {
            return id == 5 ? new SimDescription { FullName = "Cy Old" } : null;
        }
    }

    public sealed class Household
    {
        private readonly List<Sim> actors = new List<Sim>();
        public List<Sim> AllActors { get { return actors; } }
        public int DelinquentFunds { get; set; }
        public string Name { get; set; }
        public static Household ActiveHousehold { get; set; }
        public List<SimDescription> SimDescriptions = new List<SimDescription>();

        public static Household Find(ulong id)
        {
            var found = new Household();
            found.SimDescriptions.Add(new SimDescription { FullName = "Di Old" });
            return id == 6 ? found : null;
        }
    }
}

namespace Sims3.Gameplay.Interactions
{
    public enum InteractionTestResult { Pass, Def_TestFailed }
    public enum InteractionPriorityLevel { UserDirected }

    public struct InteractionPriority
    {
        public InteractionPriority(InteractionPriorityLevel level) { }
    }

    public interface InteractionDefinition
    {
        InteractionTestResult Test(ref InteractionInstanceParameters parameters, ref Sims3.UI.GreyedOutTooltipCallback tooltip);
        InteractionInstance CreateInstanceFromParameters(ref InteractionInstanceParameters parameters);
    }

    public interface IImmediateInteraction { }

    public class InteractionInstance
    {
        public Func<bool> Body;
        public bool RunInteraction() { return Body(); }
    }

    public struct InteractionInstanceParameters
    {
        public readonly Autonomy.InteractionObjectPair Pair;
        public InteractionInstanceParameters(Autonomy.InteractionObjectPair pair, Interfaces.IActor actor,
            InteractionPriority priority, bool autonomous, bool cancellable) { Pair = pair; }
    }
}

namespace Sims3.Gameplay.Autonomy
{
    public enum CommodityKind { Temperature }

    public sealed class Motives
    {
        private float temperature;
        public float GetValue(CommodityKind kind) { return temperature; }
        public void SetValue(CommodityKind kind, float value) { temperature = value; }
    }

    public sealed class InteractionObjectPair
    {
        public InteractionObjectPair(Interactions.InteractionDefinition definition, Interfaces.IGameObject target)
        {
            Target = target;
        }

        public Interfaces.IGameObject Target { get; private set; }
    }

    public abstract class Situation
    {
        public static List<Situation> sAllSituations = new List<Situation>();
        private readonly Dictionary<Sim, bool> sims = new Dictionary<Sim, bool>();
        protected Situation(Lot lot) { Lot = lot; }
        public Lot Lot { get; private set; }
        public Situation Child { get; set; }
        public ICollection<Sim> SimsWithInteractions { get { return sims.Keys; } }
    }
}

namespace Sims3.Gameplay.Utilities
{
    public enum TimeUnit { Minutes, Hours }
    public delegate void AlarmTimerCallback();
    public struct AlarmHandle
    {
        private readonly uint id;
        public AlarmHandle(uint id) { this.id = id; }
        public override string ToString() { return id.ToString(); }
    }

    public struct DateAndTime
    {
        public long Ticks;
    }

    public static class SimClock
    {
        public static DateAndTime Time;
        public static DateAndTime CurrentTime() { return Time; }
        public static DateAndTime Add(DateAndTime time, TimeUnit unit, float delta)
        {
            return new DateAndTime { Ticks = time.Ticks + (long)delta * (unit == TimeUnit.Hours ? 60 : 1) };
        }
    }

    public sealed class AlarmManager
    {
        private sealed class Timer
        {
            public DateAndTime AlarmDateAndTime;
            public AlarmTimerCallback CallBack;
        }

        private static readonly AlarmManager sWorldAlarmManager = new AlarmManager();
        private readonly Dictionary<AlarmHandle, List<Timer>> mTimers = new Dictionary<AlarmHandle, List<Timer>>();
        public string Moved;
        public static AlarmManager Global { get { return sWorldAlarmManager; } }

        public void Add(uint id, long at, AlarmTimerCallback call)
        {
            mTimers[new AlarmHandle(id)] = new List<Timer>
            {
                new Timer { AlarmDateAndTime = new DateAndTime { Ticks = at }, CallBack = call }
            };
        }

        public float GetTimeLeft(AlarmHandle handle, TimeUnit unit)
        {
            return mTimers[handle][0].AlarmDateAndTime.Ticks - SimClock.Time.Ticks;
        }

        public void SetNewAlarmTime(AlarmHandle handle, float time, TimeUnit unit)
        {
            Moved += handle + " to " + time;
        }
    }
}

namespace Sims3.Gameplay.Careers
{
    public enum OccupationNames : ulong { Medical, Business, Criminal }

    public sealed class CareerLocation
    {
        public OccupationNames Work;
    }

    public struct AcquireOccupationParameters
    {
        public readonly CareerLocation Location;
        public AcquireOccupationParameters(CareerLocation location, bool ui, bool lessons) { Location = location; }
    }

    public sealed class Career
    {
        public int Ran;
        public static CareerLocation FindClosestCareerLocation(SimDescription sim, OccupationNames work)
        {
            return work == OccupationNames.Medical ? null : new CareerLocation { Work = work };
        }

        public readonly CareerEventManager CareerEventManager = new CareerEventManager();

        public sealed class EventDaily
        {
            public void RunEvent(Career career) { career.Ran++; }
        }
    }

    public sealed class CareerEventManager
    {
        public Career.EventDaily GetRandomCareerEvent() { return new Career.EventDaily(); }
    }
}

namespace Sims3.Gameplay.ActorSystems
{
    public enum BuffNames { Germy, OnFire, Frostbitten, Sunburnt, Suntanned }

    public sealed class BuffInstance
    {
        public float mTimeoutCount;
        public bool mTimeoutPaused;
    }

    public sealed class BuffManager
    {
        public readonly Dictionary<BuffNames, BuffInstance> List = new Dictionary<BuffNames, BuffInstance>();
        public bool HasElement(BuffNames name) { return List.ContainsKey(name); }

        public BuffInstance GetElement(BuffNames name)
        {
            BuffInstance found;
            List.TryGetValue(name, out found);
            return found;
        }
    }

    public sealed class InteractionQueue
    {
        public readonly List<Interactions.InteractionInstance> InteractionList =
            new List<Interactions.InteractionInstance>();

        public bool Add(Interactions.InteractionInstance entry) { InteractionList.Add(entry); return true; }
    }

    public static class SimTemperature
    {
        public static bool IsFrozenSolid(Sim sim) { return false; }
    }
}

namespace Sims3.Gameplay.StoryProgression
{
    public abstract class StoryAction
    {
        public string Key;
        public virtual bool IsValid() { return Key == "Kill Elder"; }
        public abstract void Execute();
        public override string ToString() { return Key; }
    }

    public sealed class KillElder : StoryAction
    {
        public ulong mSimDescriptionId = 5;
        public ulong mHouseholdId = 6;
        public ulong mLotId = 7;
        public override void Execute() { mSimDescriptionId = 0; }
    }

    public sealed class StoryProgressionService
    {
        public struct StoryActionCreationParams
        {
            public readonly string ActionKey;
            public StoryActionCreationParams(string key) { ActionKey = key; }
        }

        private static readonly StoryProgressionService sService = new StoryProgressionService();
        private readonly Dictionary<string, bool> mActionFactories =
            new Dictionary<string, bool> { { "Kill Elder", true }, { "Move Out", true } };

        public static StoryAction CreateAction(StoryActionCreationParams parameters)
        {
            return sService.mActionFactories.ContainsKey(parameters.ActionKey)
                ? new KillElder { Key = parameters.ActionKey } : null;
        }
    }
}

namespace Sims3.Gameplay
{
    public static class GlobalFunctions
    {
        public static string Made;

        public static Interfaces.IGameObject CreateObjectOutOfWorld(ResourceKey key)
        {
            Made = key.Text;
            var made = new Objects.HobbiesSkills.ChemistryLab();
            Queries.Objects.Add(made);
            return made;
        }

        public static Interfaces.IGameObject CreateObjectOutOfWorld(string name, ProductVersion pack)
        {
            Made = name;
            var made = new Objects.Miscellaneous.TimePortal();
            Queries.Objects.Add(made);
            return made;
        }

        public static bool PlaceAtGoodLocation(Interfaces.IGameObject made, World.FindGoodLocationParams where, bool destroy)
        {
            Made += " at " + where.Start + " in room " + where.RequiredRoomID;
            return true;
        }
    }
}

namespace Sims3.Gameplay.PetSystems
{
    public enum PetPoolType { WildHorse }

    public sealed class PetPoolConfig
    {
        public static bool Allowed;
        public bool IsWorldAllowed(WorldType type, WorldName name) { return Allowed; }
    }

    public static class PetPoolManager
    {
        public static readonly List<SimDescription> Pool = new List<SimDescription>();
        public static List<SimDescription> GetPetsByType(PetPoolType type) { return Pool.Count == 0 ? null : Pool; }
        public static PetPoolConfig GetPetPoolConfig(PetPoolType type) { return new PetPoolConfig(); }
        private static SimDescription CreatePetByType(PetPoolType type) { return new SimDescription { FullName = "Tarpan" }; }
        public static bool AddPet(PetPoolType type, SimDescription pet) { Pool.Add(pet); return true; }
    }

    public static class WildHorses
    {
        public static void SpawnWildHorse(SimDescription horse) { new Sim(horse, 60); }
    }
}

namespace Sims3.Gameplay.Skills
{
    public enum IsDetonatableResult { CanDetonate, CantDetonate }

    public static class InventingSkill
    {
        public static IsDetonatableResult IsDetonateable(Abstracts.GameObject target)
        {
            return target.HasBeenDestroyed ? IsDetonatableResult.CantDetonate : IsDetonatableResult.CanDetonate;
        }

        public static bool DetonateObject(Abstracts.GameObject target) { return true; }
    }
}

namespace Sims3.Gameplay.Objects.Miscellaneous
{
    public sealed class TimePortal : Abstracts.GameObject
    {
        public TimePortal() : base(51) { }
        public static bool CanRunIntroSpawn { get { return false; } }
        public static void TrySpawnTimePortal() { }

        private sealed class SummonTimeTraveler : Interactions.InteractionInstance
        {
            public static readonly Interactions.InteractionDefinition Singleton = new Definition();

            private sealed class Definition : Interactions.InteractionDefinition
            {
                public Interactions.InteractionTestResult Test(ref Interactions.InteractionInstanceParameters parameters,
                    ref Sims3.UI.GreyedOutTooltipCallback tooltip)
                {
                    return Interactions.InteractionTestResult.Pass;
                }

                public Interactions.InteractionInstance CreateInstanceFromParameters(
                    ref Interactions.InteractionInstanceParameters parameters)
                {
                    return new SummonTimeTraveler();
                }
            }
        }
    }
}

namespace Sims3.Gameplay.Objects.HobbiesSkills
{
    public sealed class ChemistryLab : Abstracts.GameObject
    {
        public ChemistryLab() : base(50) { }
        public static int Chance { get { return DiscoverPotion.kChanceForDiscoverFail; } }

        private sealed class DiscoverPotion : Interactions.InteractionInstance
        {
            public static int kChanceForDiscoverFail = 2;
            public static readonly Interactions.InteractionDefinition Singleton = new Definition();

            private sealed class Definition : Interactions.InteractionDefinition
            {
                public Interactions.InteractionTestResult Test(ref Interactions.InteractionInstanceParameters parameters,
                    ref Sims3.UI.GreyedOutTooltipCallback tooltip)
                {
                    return Interactions.InteractionTestResult.Pass;
                }

                public Interactions.InteractionInstance CreateInstanceFromParameters(
                    ref Interactions.InteractionInstanceParameters parameters)
                {
                    return new DiscoverPotion();
                }
            }
        }
    }
}

namespace Sims3.Gameplay.Seasons
{
    public enum SeasonsDebugFlag { TemperatureOverride }

    public static class SeasonsManager
    {
        public static string Forced;
        public static float? Override;
        public static bool DEBUG_EnabledNoInstantiate { get { return true; } }
        public static Weather CurrentWeather { get; set; }
        public static bool CanSimBeStruckByLightning(Sim sim) { return true; }
        public static void Debug_SetTemperatureOverride(float temperature) { Override = temperature; }
        public static void Debug_AddFlags(SeasonsDebugFlag flag) { }
        public static void Debug_RemoveFlags(SeasonsDebugFlag flag) { Override = null; }

        public static void ForceRequestSnowWithIntensity(PrecipitationIntensity intensity, float hours)
        {
            Forced = "Snow " + intensity + " " + hours;
        }
    }
}

namespace Sims3.Gameplay.Actors
{
    public sealed class Sim : Abstracts.GameObject, Interfaces.IActor
    {
        private sealed class GetStruckByLightning : Interactions.InteractionInstance { }

        public string Killed;

        public Sim(string name, ulong id) : this(new SimDescription { FullName = name }, id) { }

        public Sim(SimDescription who, ulong id) : base(id)
        {
            SimDescription = who;
            who.CreatedSim = this;
            InteractionQueue = new ActorSystems.InteractionQueue();
        }

        public SimDescription SimDescription { get; private set; }
        public Household Household { get; set; }
        public Careers.Career OccupationOrSchool { get; set; }
        public Careers.OccupationNames Job;
        public Abstracts.RabbitHole RabbitHoleCurrent { get; set; }

        public bool AcquireOccupation(Careers.AcquireOccupationParameters job)
        {
            if (job.Location.Work == Careers.OccupationNames.Criminal)
                return false;
            Job = job.Location.Work;
            return true;
        }

        public readonly ActorSystems.BuffManager BuffManager = new ActorSystems.BuffManager();
        public Lot LotHome { get; set; }
        public OutfitCategories CurrentOutfitCategory { get; set; }
        public ActorSystems.InteractionQueue InteractionQueue { get; private set; }
        public bool CanBeKilled() { return Killed == null; }
        public readonly Autonomy.Motives Motives = new Autonomy.Motives();

        public bool Kill(SimDescription.DeathType cause)
        {
            Killed = cause.ToString();
            return true;
        }

        public void PushGetStruckByLightning()
        {
            InteractionQueue.InteractionList.Add(new Interactions.InteractionInstance());
            InteractionQueue.InteractionList.Add(new GetStruckByLightning());
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public sealed class Lot
    {
        private readonly ulong id;
        public Lot(ulong id) { this.id = id; }
        public ulong LotId { get { return id; } }
        public Household Household { get; set; }
        public Utilities.AlarmManager AlarmManager = Utilities.AlarmManager.Global;
        public bool IsCommunityLot { get; set; }
        public bool IsWorldLot { get; set; }
        public bool IsResidentialLot { get { return !IsCommunityLot; } }
        public bool Bare;
        public int Cost;
        public int GetUnfurnishedCost() { return Cost; }
        public Mailbox Mailbox { get; set; }
    }

    public sealed class Mailbox : Abstracts.GameObject
    {
        public Mailbox(ulong id) : base(id) { }
        public static Mailbox GetMailboxOnLot(Lot lot) { return lot.Mailbox; }
    }

    public static class PlumbBob
    {
        public static Sim SelectedActor { get; set; }
    }

    public static class LotManager
    {
        private static readonly List<Sim> List = new List<Sim>();
        public static IList<Sim> Actors { get { return List; } }
        public static readonly List<Lot> AllLots = new List<Lot>();
    }

    public static class Cheats
    {
        public sealed class TriggerAgeTransition : Interactions.InteractionInstance, Interactions.IImmediateInteraction
        {
            public static Interactions.InteractionTestResult Answer;
            public static readonly Interactions.InteractionDefinition Singleton = new Definition();

            private sealed class Definition : Interactions.InteractionDefinition
            {
                public Interactions.InteractionTestResult Test(ref Interactions.InteractionInstanceParameters parameters,
                    ref Sims3.UI.GreyedOutTooltipCallback tooltip)
                {
                    tooltip = () => "does not age";
                    return Answer;
                }

                public Interactions.InteractionInstance CreateInstanceFromParameters(
                    ref Interactions.InteractionInstanceParameters parameters)
                {
                    return new TriggerAgeTransition { Body = () => true };
                }
            }
        }
    }
}

namespace Sims3.Gameplay.Services
{
    public static class Services
    {
        public static List<Service> AllServices { get { return Service.AllServices; } }
    }

    public enum ServiceType { Burglar, Repoman, Maid }

    public sealed class Service
    {
        public static readonly List<Service> AllServices = new List<Service>();
        public readonly List<string> Calls = new List<string>();
        public ServiceType ServiceType { get; private set; }
        public bool IsRequested, Deaf;
        public string Error;
        public string ErrorAfterRequest;

        public static Service Add(string kind)
        {
            var service = new Service { ServiceType = (ServiceType)Enum.Parse(typeof(ServiceType), kind) };
            AllServices.Add(service);
            return service;
        }

        public void MakeServiceRequest(Lot lot, bool active, ObjectGuid sim)
        {
            Calls.Add("lot " + lot.LotId + " " + active + " " + sim);
            IsRequested = active && !Deaf;
            Error = ErrorAfterRequest;
        }

        public bool IsServiceRequested(Lot lot)
        {
            if (Error != null)
                throw new InvalidOperationException(Error);
            return IsRequested;
        }

        public bool IsAnySimAssignedToLot(Lot lot) { return false; }
    }

    public class ServiceSituation : Autonomy.Situation
    {
        public readonly Service Service;
        public Sim Worker;

        public ServiceSituation(Service service, Lot lot) : base(lot)
        {
            Service = service;
            sAllSituations.Add(this);
        }
    }

    public sealed class TimeTravelerSituation : ServiceSituation
    {
        public TimeTravelerSituation(Service service, Lot lot) : base(service, lot) { }
    }

    public sealed class BurglarSituation : ServiceSituation
    {
        public sealed class Steal : Autonomy.Situation
        {
            public Steal() : base(null) { }
        }

        public readonly List<Sim> Helpers = new List<Sim>();
        public BurglarSituation(Service service, Lot lot) : base(service, lot) { }
    }
}

namespace Sims3.Gameplay.Situations
{
    public sealed class HouseParty : Autonomy.Situation
    {
        public readonly Sim Host;
        public readonly string Invited;
        public readonly long Starts;

        public HouseParty(Lot lot, Sim host, List<SimDescription> guests, OutfitCategories clothes,
            Utilities.DateAndTime start) : base(lot)
        {
            Host = host;
            Invited = string.Join(", ", guests.ConvertAll(guest => guest.FullName).ToArray());
            Starts = start.Ticks;
            sAllSituations.Add(this);
        }
    }

    public sealed class JuiceKeggerParty : Autonomy.Situation
    {
        public readonly Sim Host;

        public JuiceKeggerParty(Lot lot, Sim host, List<SimDescription> guests, OutfitCategories clothes,
            Utilities.DateAndTime start) : base(lot)
        {
            Host = host;
            sAllSituations.Add(this);
        }

        public void MakePoliceShowUp(bool force)
        {
            if (!force)
                throw new InvalidOperationException("the game would draw lots");
        }
    }

    public sealed class PoliceBreakJuiceKeggerPartySituation : Autonomy.Situation
    {
        public PoliceBreakJuiceKeggerPartySituation(Lot lot) : base(lot) { sAllSituations.Add(this); }
    }

    public sealed class SimArrestSituation : Autonomy.Situation
    {
        public Sim SimToArrest;
        private SimArrestSituation(Lot lot) : base(lot) { }

        public static SimArrestSituation Create(Lot lot, Sim sim, Abstracts.RabbitHole building)
        {
            var situation = new SimArrestSituation(lot) { SimToArrest = sim };
            sAllSituations.Add(situation);
            return situation;
        }
    }

    public sealed class UFOInvasionSituation : Autonomy.Situation
    {
        public static string Last;
        public readonly Sim Invader;

        private UFOInvasionSituation(Lot lot, Sim invader) : base(lot) { Invader = invader; }

        public static UFOInvasionSituation Create(Lot lot, Sim invader, CarUFO ufo, bool fromInventory)
        {
            var situation = new UFOInvasionSituation(lot, invader);
            sAllSituations.Add(situation);
            Last = "lot " + lot.LotId + " UFO " + ufo.ObjectId;
            return situation;
        }
    }
}

namespace Sims3.Gameplay.Abstracts
{
    public sealed class RabbitHole : GameObject
    {
        public RabbitHole(ulong id) : base(id) { }
    }
}

namespace Sims3.Gameplay.CelebritySystem
{
    public sealed class CelebrityManager
    {
        public bool Closed;
        public uint Level { get; private set; }
        public void ForceSetLevel(uint level)
        {
            if (!Closed)
                Level = level;
        }
    }
}

namespace Sims3.Gameplay.Objects.Island
{
    public static class UnchartedIslandMarker
    {
        public static bool DoesLotHaveUnchartedIslandMarker(Lot lot) { return false; }
    }
}

namespace Sims3.Gameplay.Objects.Vehicles
{
    public sealed class CarUFO : Abstracts.GameObject
    {
        public bool LaserCannons;
        public bool HasJig;

        public CarUFO(ulong id) : base(id) { }
        public bool CreateInvasionJig() { return HasJig = true; }
        public void CleanupInvasionJig() { HasJig = false; }
        public bool TryPlaceInvasionJigAtRandomSpot(Lot lot, bool testOnly) { return HasJig && testOnly; }

        private sealed class InvadeCommunityLot
        {
            public static readonly Interactions.InteractionDefinition Singleton = new Definition();
            private static bool IsInvadableLotType(Lot lot) { return true; }
            private static bool DoesLotHaveShellOnIt(Lot lot) { return false; }

            private sealed class Definition : Interactions.InteractionDefinition
            {
                public Interactions.InteractionTestResult Test(ref Interactions.InteractionInstanceParameters parameters,
                    ref Sims3.UI.GreyedOutTooltipCallback tooltip)
                {
                    if (((CarUFO)parameters.Pair.Target).LaserCannons)
                        return Interactions.InteractionTestResult.Pass;
                    tooltip = () => "needs lasers";
                    return Interactions.InteractionTestResult.Def_TestFailed;
                }

                public Interactions.InteractionInstance CreateInstanceFromParameters(
                    ref Interactions.InteractionInstanceParameters parameters)
                {
                    throw new InvalidOperationException("the invasion asks the player for a lot");
                }
            }
        }
    }
}
