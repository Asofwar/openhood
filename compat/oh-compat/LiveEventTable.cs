using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;

namespace OpenHood.Compat
{
    // The names OPENHOOD_LIVE_EVENT knows. To add one, declare the members of
    // the game it uses, write its start and add a line to Entries. Sections
    // are those of the list of random events. Every rule stays in the game:
    // a start only calls it, and refuses with a reason when the game does.
    internal static class LiveEventTable
    {
        private const string Sim = "Actors.Sim";
        private const string Description = "CAS.SimDescription";
        private const string DeathType = Description + "+DeathType";
        private const string Seasons = "Seasons.SeasonsManager";
        private const string Holidays = "Seasons.HolidayManager";
        private const string Moon = "Controllers.LunarCycleManager";
        private const string Service = "Services.Service";
        private const string Story = "StoryProgression.StoryProgressionService";
        private const string StoryAction = "StoryProgression.StoryAction";
        private const string Health = "ActorSystems.HealthManager";
        private const string Buffs = "ActorSystems.BuffManager";
        private const string BuffNames = "ActorSystems.BuffNames";
        private const string Ufo = "Objects.Vehicles.CarUFO";
        private const string Invasion = Ufo + "+InvadeCommunityLot";
        private const string Alarms = "Utilities.AlarmManager";
        private const string DateAndTime = "Utilities.DateAndTime";
        private const string Clock = "Utilities.SimClock";
        private const string Mermaids = "ActorSystems.NPCMermaidManager";
        private const string Career = "Careers.Career";
        private const string CareerEvents = "Careers.CareerEventManager";
        private const string GameObject = "Abstracts.GameObject";
        private const string Fire = "Objects.Fire";
        private const string Urnstone = "Objects.Urnstone";
        private const string Editor = "CAS.CASLogic";
        private const string Panels = "CAS.CASController";

        // Shared by several events.
        private static readonly LiveMember Position = LiveMember.Value(GameObject, "Position");
        private static readonly LiveMember Floor = LiveMember.Value(GameObject, "PositionOnFloor");
        private static readonly LiveMember Outside = LiveMember.Value(GameObject, "IsOutside");
        private static readonly LiveMember CreatedSim = LiveMember.Value(Description, "CreatedSim");
        private static readonly LiveMember MailboxOf = LiveMember.Method("Core.Mailbox", "GetMailboxOnLot", "Core.Lot");
        private static readonly LiveMember X = LiveMember.Value("Vector3", "x");
        private static readonly LiveMember AllLots = LiveMember.Value("Core.LotManager", "AllLots");
        private static readonly LiveMember NoAlarm = LiveMember.Value("Utilities.AlarmHandle", "kInvalidHandle");

        // 1. The sky.
        private static readonly LiveMember DropMeteor = LiveMember.Method("Objects.Miscellaneous.Meteor",
            "TriggerMeteorEvent", "Vector3");
        private static readonly LiveMember DropShower = LiveMember.Method("Objects.Miscellaneous.MeteorShower",
            "TriggerMeteorShowerEvent", "Vector3");
        private static readonly LiveMember ForcePhase = LiveMember.Method("World", "ForceLunarPhase", "Int32");
        private static readonly LiveMember LunarEvents = LiveMember.Method(Moon, "TriggerLunarEvents");
        private static readonly LiveMember ZombieAlarm = LiveMember.Value(Moon, "mZombieAlarm");
        private static readonly LiveMember Zombies = LiveMember.Value(Moon, "sFullMoonZombies");
        private static readonly LiveMember Abduction = LiveMember.Value(
            "Core.Mailbox+Debug_TriggerAlienAbduction", "Singleton");
        private static readonly LiveMember AlienVisit = LiveMember.Value(
            "Core.Mailbox+Debug_TriggerAlienVisit", "Singleton");
        private static readonly LiveMember Invade = LiveMember.Value(Invasion, "Singleton");
        private static readonly LiveMember InvasionJig = LiveMember.Method(Ufo, "CreateInvasionJig");
        private static readonly LiveMember PlaceInvasion = LiveMember.Method(Ufo, "TryPlaceInvasionJigAtRandomSpot",
            "Core.Lot", "Boolean");
        private static readonly LiveMember RemoveInvasion = LiveMember.Method(Ufo, "CleanupInvasionJig");
        private static readonly LiveMember InvadableLot = LiveMember.Method(Invasion, "IsInvadableLotType", "Core.Lot");
        private static readonly LiveMember ShellOn = LiveMember.Method(Invasion, "DoesLotHaveShellOnIt", "Core.Lot");
        private static readonly LiveMember Uncharted = LiveMember.Method("Objects.Island.UnchartedIslandMarker",
            "DoesLotHaveUnchartedIslandMarker", "Core.Lot");
        private static readonly LiveMember CommunityLot = LiveMember.Value("Core.Lot", "IsCommunityLot");
        private static readonly LiveMember NewInvasion = LiveMember.Method("Situations.UFOInvasionSituation",
            "Create", "Core.Lot", Sim, Ufo, "Boolean");

        // 2. Weather and seasons.
        private static readonly LiveMember SeasonsExist = LiveMember.Value(Seasons, "DEBUG_EnabledNoInstantiate");
        private static readonly LiveMember ForceWeather = LiveMember.Method(Seasons, "ForceRequestWeather",
            "Weather", "Single");
        private static readonly LiveMember ForceSeason = LiveMember.Method(Seasons, "ForceRequestSeason", "Season");
        private static readonly LiveMember CurrentWeather = LiveMember.Value(Seasons, "CurrentWeather");
        private static readonly LiveMember CurrentSeason = LiveMember.Value(Seasons, "CurrentSeason");
        private static readonly LiveMember LightningAllowed = LiveMember.Method(Seasons,
            "CanSimBeStruckByLightning", Sim);
        private static readonly LiveMember StrikeSim = LiveMember.Method(Sim, "PushGetStruckByLightning");
        private static readonly LiveMember StrikeGround = LiveMember.Value(
            "Core.Terrain+DEBUG_LightningStrike", "Singleton");
        private static readonly LiveMember TerrainOf = LiveMember.Value("Core.Terrain", "Singleton");
        private static readonly LiveMember NewHit = LiveMember.Constructor("GameObjectHit", "GameObjectHitType");
        private static readonly LiveMember HitPoint = LiveMember.Value("GameObjectHit", "mPoint");
        private static readonly LiveMember HolidayManager = LiveMember.Value(Holidays, "sInstance");
        private static readonly LiveMember Holiday = LiveMember.Value(Holidays, "mCurrentHoliday");
        private static readonly LiveMember HolidaySeason = LiveMember.Value(Holidays, "mCurrentSeason");
        private static readonly LiveMember HolidayDate = LiveMember.Value(Holidays, "mStartDateTimeOfHoliday");
        private static readonly LiveMember ClearHoliday = LiveMember.Method(Holidays, "ClearCurrentHoliday");
        private static readonly LiveMember SetHoliday = LiveMember.Method(Holidays, "SetHoliday");
        private static readonly LiveMember HolidayStarts = LiveMember.Method(Holidays, "OnHolidayStarted");
        private static readonly LiveMember Now = LiveMember.Method(Clock, "CurrentTime");
        private static readonly LiveMember TrickOrTreaters = LiveMember.Method("Situations.TrickOrTreatSituation",
            "SendNPCTrickOrTreaters");

        // 3. Fire and accidents.
        private static readonly LiveMember AddFire = LiveMember.Method("Controllers.FireManager", "AddFire",
            "Vector3", "Boolean");
        private static readonly LiveMember Repairable = LiveMember.Value(GameObject, "Repairable");
        private static readonly LiveMember Broken = LiveMember.Value("ObjectComponents.RepairableComponent", "Broken");
        private static readonly LiveMember ByHandyman = LiveMember.Method("ObjectComponents.RepairableComponent",
            "CanBeRepairedByHandyman");
        private static readonly LiveMember ForceBreak = LiveMember.Value(
            "ObjectComponents.RepairableComponent+DEBUG_ForceBreak", "Singleton");
        private static readonly LiveMember AddBuff = LiveMember.Method(Buffs, "AddElement",
            BuffNames, "ActorSystems.Origin");

        // 4. Services.
        private static readonly LiveMember Services = LiveMember.Value("Services.Services", "AllServices");
        private static readonly LiveMember ServiceKind = LiveMember.Value(Service, "ServiceType");
        private static readonly LiveMember RequestService = LiveMember.Method(Service, "MakeServiceRequest",
            "Core.Lot", "Boolean", "ObjectGuid");
        private static readonly LiveMember Requested = LiveMember.Method(Service, "IsServiceRequested", "Core.Lot");
        private static readonly LiveMember Assigned = LiveMember.Method(Service, "IsAnySimAssignedToLot", "Core.Lot");
        private static readonly LiveMember ServiceOf = LiveMember.Value("Services.ServiceSituation", "Service");
        private static readonly LiveMember SituationLot = LiveMember.Value("Autonomy.Situation", "Lot");
        private static readonly LiveMember Household = LiveMember.Value(Sim, "Household");
        private static readonly LiveMember Delinquent = LiveMember.Value("CAS.Household", "DelinquentFunds");

        // 5. Death and ghosts.
        private static readonly LiveMember CanBeKilled = LiveMember.Method(Sim, "CanBeKilled");
        private static readonly LiveMember Kill = LiveMember.Method(Sim, "Kill", DeathType);
        private static readonly LiveMember IsDead = LiveMember.Value(Description, "IsDead");
        private static readonly LiveMember DeathStyle = LiveMember.Value(Description, "DeathStyle");
        private static readonly LiveMember IsHuman = LiveMember.Value(Description, "IsHuman");
        private static readonly LiveMember IsGhost = LiveMember.Value(Description, "IsGhost");
        private static readonly LiveMember IsVampire = LiveMember.Value(Description, "IsVampire");
        private static readonly LiveMember IsMermaid = LiveMember.Value(Description, "IsMatureMermaid");
        private static readonly LiveMember DeadSim = LiveMember.Value(Urnstone, "DeadSimsDescription");
        private static readonly LiveMember Ghost = LiveMember.Value(Urnstone, "MyGhost");
        private static readonly LiveMember SpawnGhost = LiveMember.Value(Urnstone + "+DEBUG_SpawnGhost", "Singleton");

        // 6. Guests and neighbours.
        private static readonly LiveMember WelcomeWagon = LiveMember.Value(
            "Core.Mailbox+DEBUG_TriggerWelcomeWagon", "Singleton");
        private static readonly LiveMember Visitor = LiveMember.Value("Core.Cheats+ForceVisitor", "Singleton");
        private static readonly LiveMember After = LiveMember.Method(Clock, "Add",
            DateAndTime, "Utilities.TimeUnit", "Single");
        private static readonly LiveMember NpcParty = LiveMember.Method("Situations.NpcParty", "StartNpcParty",
            DateAndTime, "OutfitCategories", "Situations.Party+PartyType");
        private static readonly LiveMember RunningParty = LiveMember.Value("Situations.NpcParty", "sNpcParty");
        private static readonly Dictionary<string, LiveMember> Parties = new Dictionary<string, LiveMember>
        {
            { "house", PartyOf("House") },
            { "pool", PartyOf("Pool") },
            { "costume", PartyOf("Costume") },
            { "feast", PartyOf("Feast") },
            { "juice-kegger", PartyOf("JuiceKegger", "Boolean") },
            { "bonfire", PartyOf("Bonfire", "Boolean") },
            { "video-game-lan", PartyOf("VideoGameLAN", "Boolean") },
            { "masquerade-ball", PartyOf("MasqueradeBall", "Boolean") },
            { "tailgating", PartyOf("Tailgating", "Boolean") },
            { "victory", PartyOf("Victory", "Boolean") }
        };
        private static readonly LiveMember NewHouseParty = LiveMember.Constructor("Situations.HouseParty",
            "Core.Lot", Sim, "List<" + Description + ">", "OutfitCategories", DateAndTime);
        private static readonly LiveMember NewKegger = LiveMember.Constructor("Situations.JuiceKeggerParty",
            "Core.Lot", Sim, "List<" + Description + ">", "OutfitCategories", DateAndTime);
        private static readonly LiveMember Protest = LiveMember.Value(
            "Situations.ImprovedProtestSituation+DEBUG_TriggerImprovedProtest", "Singleton");
        private static readonly LiveMember ParentsLeave = LiveMember.Value(
            "Situations.ParentsLeavingTownSituation+DEBUG_HaveParentsTakeFreeVacation", "Singleton");
        private static readonly LiveMember Brawl = LiveMember.Method("Situations.BarBrawlSituation", "Create",
            Sim, Sim, "Interactions.InteractionPriority", "Boolean", "Boolean");
        private static readonly LiveMember YoungAdult = LiveMember.Value(Description, "YoungAdultOrAbove");

        // 7. Animals.
        private static readonly LiveMember PetsOf = LiveMember.Method("PetSystems.PetPoolManager", "GetPetsByType",
            "PetSystems.PetPoolType");
        private static readonly LiveMember SendStray = LiveMember.Method("PetSystems.StrayPets", "SendStrayToLot",
            Description, "Core.Lot", "Single");
        private static readonly LiveMember StrayStays = LiveMember.Value("PetSystems.StrayPets", "kVisitLengthMin");
        private static readonly LiveMember SpawnHorse = LiveMember.Method("PetSystems.WildHorses", "SpawnWildHorse",
            Description);
        private static readonly LiveMember SpawnUnicorn = LiveMember.Method("PetSystems.UnicornPool",
            "SpawnNPCUnicorn", "Boolean");
        private static readonly LiveMember NeighborLitter = LiveMember.Value(
            "PetSystems.PetAdoption+DEBUG_AddNeighborBabyPet", "Singleton");
        private static readonly LiveMember TrySpawn = LiveMember.Method("Abstracts.ObjectSpawner",
            "ForceAnUnscheduledSpawnAttempt");
        private static readonly LiveMember Spawned = LiveMember.Value("Abstracts.ObjectSpawner", "mObjectSet");

        // 8. The sea.
        private static readonly LiveMember NewAttack = LiveMember.Constructor("Controllers.KrakenAttackParams",
            "Interfaces.IBoat");
        private static readonly LiveMember KrakenAttack = LiveMember.Method("Controllers.KrakenManager",
            "KrakenAttackOneShot", "Object");
        private static readonly LiveMember AttackSucceeded = LiveMember.Value("Controllers.KrakenAttackParams",
            "AttackSucceeded");
        private static readonly LiveMember InWorldNow = LiveMember.Value(GameObject, "InWorld");
        private static readonly LiveMember Closed = LiveMember.Value(GameObject, "InteractionsDisabled");
        private static readonly LiveMember Driver = LiveMember.Value("Objects.Vehicles.Boat", "Driver");
        private static readonly LiveMember DivingLot = LiveMember.Value("Core.Lot", "IsDivingLot");
        private static readonly LiveMember RequestMermaid = LiveMember.Method(Mermaids, "RequestNPCMermaidToDiveLot",
            "Core.Lot", "Single");
        private static readonly LiveMember MermaidRequests = LiveMember.Value(Mermaids, "sNPCMermaidDiveLotRequests");
        private static readonly LiveMember MermaidHousehold = LiveMember.Value("CAS.Household", "MermaidHousehold");
        private static readonly LiveMember Members = LiveMember.Value("CAS.Household", "SimDescriptions");
        private static readonly LiveMember SharkAttack = LiveMember.Value(
            "Objects.MarineLife.Shark+DEBUG_AttackAndKillMySim", "Singleton");

        // 9. Health, life and work.
        private static readonly LiveMember HealthOf = LiveMember.Value(Description, "HealthManager");
        private static readonly LiveMember GetSick = LiveMember.Method(Health, "GetSick");
        private static readonly LiveMember Incubation = LiveMember.Value(Health, "mSickIncubationAlarm");
        private static readonly LiveMember Germy = LiveMember.Value(BuffNames, "Germy");
        private static readonly LiveMember GetPregnant = LiveMember.Value(
            "ActorSystems.Pregnancy+DEBUG_GetPregnant", "Singleton");
        // The game's switch does not ask, a Sim would.
        private static readonly LiveMember Related = LiveMember.Method(Sim, "IsBloodRelated", Sim);
        private static readonly LiveMember PregnancyOf = LiveMember.Value(Description, "Pregnancy");
        private static readonly LiveMember PregnancyHour = LiveMember.Value("ActorSystems.Pregnancy", "mHourOfPregnancy");
        private static readonly LiveMember PregnancyHours = LiveMember.Value("ActorSystems.Pregnancy",
            "kHoursOfPregnancy");
        private static readonly LiveMember PetHours = LiveMember.Value("ActorSystems.PetPregnancy",
            "kHoursOfPetPregnancy");
        private static readonly LiveMember NextHour = LiveMember.Method("ActorSystems.Pregnancy", "HourlyCallback");
        private static readonly LiveMember AgeUp = LiveMember.Value("Core.Cheats+TriggerAgeTransition", "Singleton");
        private static readonly LiveMember Age = LiveMember.Value(Description, "Age");
        private static readonly LiveMember Occupation = LiveMember.Value(Sim, "OccupationOrSchool");
        private static readonly LiveMember Workplace = LiveMember.Method(Career, "FindClosestCareerLocation",
            Description, "Careers.OccupationNames");
        private static readonly LiveMember NewJob = LiveMember.Constructor("Careers.AcquireOccupationParameters",
            "Careers.CareerLocation", "Boolean", "Boolean");
        private static readonly LiveMember TakeJob = LiveMember.Method(Sim, "AcquireOccupation",
            "Careers.AcquireOccupationParameters");
        private static readonly LiveMember EventsOf = LiveMember.Value(Career, "CareerEventManager");
        private static readonly LiveMember CareerEvent = LiveMember.Method(CareerEvents, "GetRandomCareerEvent");
        private static readonly LiveMember CareerOffer = LiveMember.Method(CareerEvents, "GetRandomOpportunityEvent");
        private static readonly LiveMember RunCareerEvent = LiveMember.Method(Career + "+EventDaily", "RunEvent", Career);
        private static readonly LiveMember OpportunityCall = LiveMember.Value(
            "Opportunities.DEBUG_PlaceOpportunityCallNow", "Singleton");
        private static readonly LiveMember OpportunityOf = LiveMember.Method("Opportunities.OpportunityManager",
            "GetStaticOpportunity", "Opportunities.OpportunityNames");
        private static readonly LiveMember AddOpportunity = LiveMember.Method("Opportunities.DEBUG_AddOpportunity",
            "DebugAddOpportunity", Sim, "Opportunities.Opportunity", "Boolean");
        private static readonly LiveMember OpportunitiesOf = LiveMember.Value(Sim, "OpportunityManager");
        private static readonly LiveMember ActiveOpportunities = LiveMember.Value("Opportunities.OpportunityManager",
            "List");
        private static readonly LiveMember OpportunityName = LiveMember.Value("Opportunities.Opportunity", "Guid");

        // A later stage of an event that lasts for days.
        private static readonly LiveMember TownAlarms = LiveMember.Value(Alarms, "Global");
        private static readonly LiveMember AlarmsOfLot = LiveMember.Value("Core.Lot", "AlarmManager");
        private static readonly LiveMember Timers = LiveMember.Value(Alarms, "mTimers");
        private static readonly LiveMember CallBack = LiveMember.Value(Alarms + "+Timer", "CallBack");
        private static readonly LiveMember RingsAt = LiveMember.Value(Alarms + "+Timer", "AlarmDateAndTime");
        private static readonly LiveMember Ticks = LiveMember.Value(DateAndTime, "Ticks");
        private static readonly LiveMember TimeLeft = LiveMember.Method(Alarms, "GetTimeLeft",
            "Utilities.AlarmHandle", "Utilities.TimeUnit");
        private static readonly LiveMember SetAlarm = LiveMember.Method(Alarms, "SetNewAlarmTime",
            "Utilities.AlarmHandle", "Single", "Utilities.TimeUnit");
        private static readonly LiveMember BuffOf = LiveMember.Method(Buffs, "GetElement", BuffNames);
        private static readonly LiveMember BuffTime = LiveMember.Value("ActorSystems.BuffInstance", "mTimeoutCount");
        private static readonly LiveMember BuffWaits = LiveMember.Value("ActorSystems.BuffInstance", "mTimeoutPaused");

        // 10. Objects.
        private static readonly LiveMember DebugInteractions = LiveMember.Method(GameObject, "AddDebugInteractions",
            "List<Interactions.InteractionDefinition>");

        // 11. The town.
        private static readonly LiveMember StoryService = LiveMember.Value(Story, "sService");
        private static readonly LiveMember StoryKinds = LiveMember.Value(Story, "mActionFactories");
        private static readonly LiveMember NewStoryRequest = LiveMember.Constructor(
            Story + "+StoryActionCreationParams", "String");
        private static readonly LiveMember NewStory = LiveMember.Method(Story, "CreateAction",
            Story + "+StoryActionCreationParams");
        private static readonly LiveMember StoryValid = LiveMember.Method(StoryAction, "IsValid");
        private static readonly LiveMember SimOfId = LiveMember.Method(Description, "Find", "UInt64");
        private static readonly LiveMember HouseholdOfId = LiveMember.Method("CAS.Household", "Find", "UInt64");
        private static readonly LiveMember RunStory = LiveMember.Method(StoryAction, "Execute");

        // 12. The editor of Sims.
        private static readonly LiveMember SubState = LiveMember.Method("GameStates", "GetInWorldSubState");
        private static readonly LiveMember StateId = LiveMember.Value("InWorldSubState", "StateId");
        private static readonly LiveMember NextState = LiveMember.Value("GameStates", "NextInWorldStateId");
        private static readonly LiveMember ToFullEditor = LiveMember.Method("GameStates", "TransitionToCASMode");
        private static readonly LiveMember ToDresser = LiveMember.Method("GameStates", "TransitionToCASDresserMode");
        private static readonly LiveMember ToMirror = LiveMember.Method("GameStates", "TransitionToCASMirrorMode");
        private static readonly LiveMember EditorLogic = LiveMember.Method(Editor, "GetSingleton");
        private static readonly LiveMember LoadEdited = LiveMember.Method(Editor, "LoadSim",
            Description, "OutfitCategories", "Int32");
        private static readonly LiveMember EditsCopy = LiveMember.Value(Editor, "UseTempSimDesc");
        private static readonly LiveMember EditorBusy = LiveMember.Method(Editor, "IsProcessing");
        private static readonly LiveMember DropChanges = LiveMember.Method(Editor, "RequestClearChangeReport");
        private static readonly LiveMember Outfit = LiveMember.Value(Sim, "CurrentOutfitCategory");
        private static readonly LiveMember IsBot = LiveMember.Value(Description, "IsEP11Bot");
        private static readonly LiveMember IsBaby = LiveMember.Value(Description, "Baby");
        private static readonly LiveMember Expects = LiveMember.Value(Description, "IsPregnant");
        private static readonly LiveMember ShowsPregnancy = LiveMember.Value(Description, "IsVisuallyPregnant");
        private static readonly LiveMember EditorPanels = LiveMember.Value(Panels, "Singleton");
        private static readonly LiveMember OpenPanel = LiveMember.Value(Panels, "CurrentState");
        private static readonly LiveMember PanelKind = LiveMember.Value("CAS.CASState", "mTopState");
        private static readonly LiveMember NoPanel = LiveMember.Value("CAS.CASState", "None");
        private static readonly LiveMember ShowPanel = LiveMember.Method(Panels, "SetCurrentState", "CAS.CASState");
        private static readonly LiveMember AllowCamera = LiveMember.Method(Panels, "AllowCameraMovement", "Boolean");
        private static readonly LiveMember UiModels = LiveMember.Value("UI.Responder", "Instance");
        private static readonly LiveMember HudOf = LiveMember.Value("UI.Responder", "HudModel");
        private static readonly LiveMember TakePortraits = LiveMember.Method("UI.HudModel", "NotifySimChanged",
            "ObjectGuid");
        private static readonly LiveMember EditorLoads = LiveMember.Method("CAS.LoadScreen", "Loading");
        private static readonly LiveMember DialogsOn = LiveMember.Value("ModalDialog", "EnableModalDialogs");
        private static readonly LiveMember UnlockSpeed = LiveMember.Method("Gameflow", "UnlockGameSpeed");

        // The game's clock stands in the editor, so a stay is real time.
        private static readonly Stopwatch Watch = Stopwatch.StartNew();
        private static Func<double> realSeconds = () => Watch.Elapsed.TotalSeconds;

        // The name, the section, what the game needs, and the start.
        internal static readonly LiveEventEntry[] Entries =
        {
            new LiveEventEntry("meteor", 1, "EP2 and a free place near the selected Sim or the mailbox", Meteor),
            new LiveEventEntry("meteor-shower", 1, "EP11 and a free place near the selected Sim or the mailbox", MeteorShower),
            new LiveEventEntry("full-moon", 1, "EP7", FullMoon),
            new LiveEventEntry("abduction", 1, "EP8, a teen or older Sim at home and an alien in town", run =>
                AtMailbox(run, Abduction, "Situations.AlienAbductionSituation")),
            new LiveEventEntry("alien-visit", 1, "EP8 and an alien of the alien household who is not in the world", run =>
                AtMailbox(run, AlienVisit, "Situations.AlienSituation")),
            new LiveEventEntry("ufo", 1, "EP8, a UFO with laser cannons that the selected Sim may use now and a community lot with room", UfoInvasion),
            new LiveEventEntry("weather", 2, "EP8 and a town with seasons", Weather),
            new LiveEventEntry("season", 2, "EP8 and a town with seasons", Season),
            new LiveEventEntry("lightning", 2, "EP8; the Sim must be outside without a roof", Lightning),
            new LiveEventEntry("rainbow", 2, "EP8 and a town with seasons", run =>
            {
                HasSeasons(run);
                LiveEventWorld.Rainbow(run);
            }),
            new LiveEventEntry("temperature", 2, "EP8, a town with seasons and a Sim of the household outside", run =>
            {
                HasSeasons(run);
                LiveEventWorld.Temperature(run);
            }),
            new LiveEventEntry("outside", 2, "a mailbox at home and a Sim of the household indoors",
                LiveEventWorld.GoOutside),
            new LiveEventEntry("holiday", 2, "EP8 and the home town", HolidayToday),
            new LiveEventEntry("trick-or-treat", 2, "EP8 and a child or teen of another household at home", TrickOrTreat),
            new LiveEventEntry("fire", 3, "the selected Sim on the home lot", StartFire),
            new LiveEventEntry("breakdown", 3, "an unbroken object on the home lot that can break", Breakdown),
            new LiveEventEntry("electrocution", 3, "a Sim that can be killed", run => Die(run, "Electrocution", LiveEventSteps.Selected(run))),
            new LiveEventEntry("accident", 3, "EP7 for chemistry or EP2 for inventing, and room at the mailbox",
                LiveEventWorld.Accident),
            new LiveEventEntry("explosion", 3, "an object on the home lot that the game would detonate",
                LiveEventWorld.Explosion),
            new LiveEventEntry("buff", 3, "a Sim that can have the moodlet", GiveBuff),
            new LiveEventEntry("burglar", 4, "no burglar on the way", run => Send(run, "Burglar")),
            new LiveEventEntry("repo-man", 4, "no repo man on the way", run => Send(run, "Repoman")),
            new LiveEventEntry("service", 4, "a service that is not on the way", run => Send(run, null)),
            new LiveEventEntry("death", 5, "a Sim that can be killed", run =>
                Die(run, null, LiveEventSteps.Selected(run))),
            new LiveEventEntry("death-other", 5, "another Sim on the home lot that can be killed", DieAnother),
            new LiveEventEntry("ghost", 5, "an urnstone or tombstone whose ghost is not out", RaiseGhost),
            new LiveEventEntry("welcome-wagon", 6, "the option for the welcome wagon", run =>
                AtMailbox(run, WelcomeWagon, "Situations.WelcomeWagonSituation")),
            new LiveEventEntry("visitor", 6, "a Sim of another household in the world", run =>
                LiveEventSteps.Interactions(run, "Core.VisitLot", () =>
                    LiveEventSteps.Interact(run, Visitor, Mailbox(run), LiveEventSteps.Selected(run)))),
            new LiveEventEntry("party", 6, "a host with enough guests, no other party of neighbours", Party),
            new LiveEventEntry("house-party", 6, "a home lot and enough grown Sims of other homes in the world", run =>
                HouseParty(run, "HouseParty", NewHouseParty)),
            new LiveEventEntry("kegger", 6, "EP9, a home lot and enough grown Sims of other homes in the world", run =>
            {
                LiveEventSteps.Pack(run, "EP9");
                HouseParty(run, "JuiceKeggerParty", NewKegger);
            }),
            new LiveEventEntry("party-police", 6, "EP9, a juice party that goes on and a police station in town",
                LiveEventWorld.PartyPolice),
            new LiveEventEntry("arrest", 4, "a Sim inside a building it cannot be seen in and a police station in town",
                LiveEventWorld.Arrest),
            new LiveEventEntry("celebrity", 6, "EP3 and a Sim the game lets be famous", LiveEventWorld.Celebrity),
            new LiveEventEntry("paparazzi", 6, "EP3, a famous selected Sim and a paparazzo in the world",
                LiveEventWorld.Paparazzi),
            new LiveEventEntry("role", 6, "a town with this role, at an hour when it is filled", LiveEventWorld.FillRole),
            new LiveEventEntry("go", 6, "a community lot of this kind in town", LiveEventWorld.Go),
            new LiveEventEntry("watch", 6, "a situation of this class that goes on already", LiveEventSteps.Running),
            new LiveEventEntry("protest", 6, "EP9", run => WithSelected(run, "EP9", Protest,
                "Situations.ImprovedProtestSituation")),
            new LiveEventEntry("bar-brawl", 6, "EP3 and two grown Sims on one lot", BarBrawl),
            new LiveEventEntry("parents-leave", 6, "EP4, the home town, and a teen with grown Sims in the household", run =>
                WithSelected(run, "EP4", ParentsLeave, "Situations.ParentsLeavingTownSituation")),
            new LiveEventEntry("stray", 7, "EP5 and a stray that is not in the world", Stray),
            new LiveEventEntry("wild-horse", 7, "EP5 and a town where wild horses live", WildHorse),
            new LiveEventEntry("wildlife", 7, "EP5, a home lot and a town where the animal lives", LiveEventWorld.Wildlife),
            new LiveEventEntry("unicorn", 7, "EP5, the home town and a unicorn in its pool", Unicorn),
            new LiveEventEntry("minor-pet", 7, "EP5 and a spawner that is active at this hour", run =>
                Spawn(run, "minorpet")),
            new LiveEventEntry("spawn", 7, "a spawner of this kind that is active at this hour", run => Spawn(run, "")),
            new LiveEventEntry("neighbour-litter", 7, "EP5", run =>
            {
                LiveEventSteps.Pack(run, "EP5");
                object sim = LiveEventSteps.Selected(run);
                LiveEventSteps.Interact(run, NeighborLitter, sim, sim);
            }),
            new LiveEventEntry("kraken", 8, "EP10 and a boat over deep water", Kraken),
            new LiveEventEntry("mermaid", 8, "EP10 and a diving lot", Mermaid),
            new LiveEventEntry("shark", 8, "EP10 and a shark in the world: a diving lot with a diver", Shark),
            new LiveEventEntry("alarm", 9, "an alarm of the game whose method has this name", RingAlarm),
            new LiveEventEntry("buff-end", 9, "a moodlet of the selected Sim that ends by itself", EndBuff),
            new LiveEventEntry("illness", 9, "EP8 and a Sim that is no toddler, immune, vaccinated or sick lately", Illness),
            new LiveEventEntry("pregnancy", 9, "a man and a woman of the town, not in a university town", Pregnancy),
            new LiveEventEntry("birth", 9, "a pregnant Sim in the household", Birth),
            new LiveEventEntry("birthday", 9, "a Sim that ages, in the home town", Birthday),
            new LiveEventEntry("job", 9, "a workplace in town and a Sim old enough for the work", Job),
            new LiveEventEntry("career-event", 9, "a career or school with an event for today", run =>
                AtWork(run, CareerEvent, "career event")),
            new LiveEventEntry("career-opportunity", 9, "a career or school with an offer", run =>
                AtWork(run, CareerOffer, "opportunity")),
            new LiveEventEntry("opportunity", 9, "an opportunity the selected Sim may have", Opportunity),
            new LiveEventEntry("object", 10, "an object on the home lot with this debug interaction", ObjectEvent),
            new LiveEventEntry("place", 10, "a mailbox at home with room beside it", LiveEventWorld.PlaceObject),
            new LiveEventEntry("evil-gnome-mail", 10, "EP8 and a household without an evil gnome", LiveEventWorld.EvilGnome),
            new LiveEventEntry("time-portal", 10, "EP11 and a town without a time portal", LiveEventWorld.TimePortal),
            new LiveEventEntry("time-traveler", 10, "EP11 and a traveler who is not in town", LiveEventWorld.TimeTraveler),
            new LiveEventEntry("story", 11, "a household or Sim the action fits", TownStory),
            new LiveEventEntry("cas", 12, "live mode; except for new, a Sim in an outfit the editor takes", EditSim),
            new LiveEventEntry("household", 13, "the choice of a household and a household of the town",
                LiveEventHousehold.PlayExisting, LiveEventHousehold.IsMenuOpen),
            new LiveEventEntry("move-in", 13, "the choice of a household, a family of the library and an empty house",
                LiveEventHousehold.MoveIn, LiveEventHousehold.IsMenuOpen)
        };

        internal static string[] Names
        {
            get { return Array.ConvertAll(Entries, entry => entry.Name); }
        }

        internal static LiveEventEntry Find(string name)
        {
            return Array.Find(Entries, entry => entry.Name == name);
        }

        private static LiveMember PartyOf(string kind, params string[] rest)
        {
            var parameters = new List<string> { DateAndTime };
            parameters.AddRange(rest);
            return LiveMember.Method("Situations.Npc" + kind + "Party", "StartNpc" + kind + "Party",
                parameters.ToArray());
        }

        // Most of the game's switches for a home lot are on its mailbox.
        internal static object Mailbox(LiveEvent run)
        {
            object mailbox = run.Game.Call(MailboxOf, null, LiveEventSteps.Home(run));
            LiveEventSteps.Require(run, mailbox != null, "the home lot has no mailbox");
            return mailbox;
        }

        private static void AtMailbox(LiveEvent run, LiveMember interaction, string situation)
        {
            LiveEventSteps.Situations(run, situation, () =>
                LiveEventSteps.Interact(run, interaction, Mailbox(run), LiveEventSteps.Selected(run)), null);
        }

        private static void WithSelected(LiveEvent run, string pack, LiveMember interaction, string situation)
        {
            LiveEventSteps.Pack(run, pack);
            object sim = LiveEventSteps.Selected(run);
            LiveEventSteps.Situations(run, situation, () => LiveEventSteps.Interact(run, interaction, sim, sim), null);
        }

        private static void Meteor(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP2");
            Strike(run, "Objects.Miscellaneous.Meteor", DropMeteor, "the meteor");
        }

        private static void MeteorShower(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP11");
            Strike(run, "Objects.Miscellaneous.MeteorShower", DropShower, "the meteors");
        }

        // The game looks for open ground around the point and finds none in a
        // house. For a Sim indoors the point is the mailbox of its home lot.
        private static void Strike(LiveEvent run, string type, LiveMember drop, string what)
        {
            var game = run.Game;
            object target = LiveEventSteps.Selected(run);
            string aim = "";
            object lot = game.Is(Outside, target) ? null : game.Get(LiveEventSteps.LotHome, target);
            object mailbox = lot == null ? null : game.Call(MailboxOf, null, lot);
            if (mailbox != null)
            {
                target = mailbox;
                aim = ", aimed at the mailbox of the home lot because the selected Sim is indoors";
            }
            object at = game.Get(Position, target);
            LiveEventSteps.Objects(run, type, () => game.Call(drop, null, at),
                "the game found no place for " + what + " at " + at + aim, aim);
        }

        // Phase 0 is the full moon. It stays until the next day of the cycle.
        private static void FullMoon(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP7");
            LiveEventSteps.Selected(run);
            var game = run.Game;
            game.Call(ForcePhase, null, 0);
            game.Call(LunarEvents, null);
            LiveEventSteps.Require(run, !game.Get(ZombieAlarm).Equals(game.Get(NoAlarm)),
                "the game set no alarm for the zombies of a full moon");
            run.Follow(() => LiveGame.Items(game.Get(Zombies)).ConvertAll(item => game.Get(CreatedSim, item)),
                () => game.Get(ZombieAlarm).Equals(game.Get(NoAlarm)) ? run.End("the sun rose")
                    : "full moon, " + LiveGame.Items(game.Get(Zombies)).Count + " Sims became zombies");
        }

        // The interaction asks the player for a lot, so only its test runs here.
        private static void UfoInvasion(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            var game = run.Game;
            object pilot = LiveEventSteps.Selected(run);
            string answer = "there is no UFO in the world";
            object ufo = new List<object>(game.Objects(Ufo)).Find(item =>
                LiveEventSteps.Ask(run, game.Get(Invade), item, pilot, null, out answer) != null);
            LiveEventSteps.Require(run, ufo != null, answer);
            LiveEventSteps.Require(run, (bool)game.Call(InvasionJig, ufo), "the UFO got no place holder to land");
            object lot = LiveGame.Items(game.Get(AllLots)).Find(item => game.Is(CommunityLot, item)
                && (bool)game.Call(InvadableLot, null, item) && !(bool)game.Call(ShellOn, null, item)
                && !(bool)game.Call(Uncharted, null, item) && (bool)game.Call(PlaceInvasion, ufo, item, true));
            if (lot == null)
            {
                game.Call(RemoveInvasion, ufo);
                throw run.Refuse("no community lot has room for the UFO");
            }
            LiveEventSteps.Situations(run, "Situations.UFOInvasionSituation",
                () => game.Call(NewInvasion, null, lot, pilot, ufo, false), null);
        }

        private static void HasSeasons(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            LiveEventSteps.Require(run, run.Game.Is(SeasonsExist), "this town has no seasons");
        }

        private static void Weather(LiveEvent run)
        {
            HasSeasons(run);
            var game = run.Game;
            object wanted;
            if (!LiveEventWorld.Storm(run, out wanted))
            {
                wanted = LiveEventSteps.Choose(run, "Weather", "Rain");
                game.Call(ForceWeather, null, wanted, 3f);
            }
            bool seen = false;
            run.Follow(null, () =>
            {
                object now = game.Get(CurrentWeather);
                seen |= now.Equals(wanted);
                return !now.Equals(wanted) && seen ? run.End("the weather is " + now + " again")
                    : "the weather is " + now + (seen ? "" : ", " + wanted + " is requested");
            });
        }

        private static void Season(LiveEvent run)
        {
            HasSeasons(run);
            object wanted = LiveEventSteps.Choose(run, "Season", null);
            run.Game.Call(ForceSeason, null, wanted);
            run.Follow(null, () =>
            {
                object now = run.Game.Get(CurrentSeason);
                return now.Equals(wanted) ? run.End("the season is " + now) : "the season is " + now;
            });
        }

        // The Sim itself, or the ground a few steps from it.
        private static void Lightning(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            if (LiveEventSteps.Choose(run, new[] { "sim", "ground" }, "sim") == "sim")
            {
                LiveEventSteps.Require(run, (bool)game.Call(LightningAllowed, null, sim),
                    "the game keeps lightning off " + game.Name(sim));
                LiveEventSteps.Interactions(run, Sim + "+GetStruckByLightning", () => game.Call(StrikeSim, sim));
                return;
            }
            object hit = game.Call(NewHit, null, "Terrain");
            object point = game.Get(Position, sim);
            game.Set(X, point, (float)game.Get(X, point) + 4);
            game.Set(HitPoint, hit, point);
            string answer;
            object strike = LiveEventSteps.TryInteract(run, game.Get(StrikeGround), game.Get(TerrainOf), sim, hit,
                out answer);
            LiveEventSteps.Require(run, strike != null, answer);
        }

        // The alarm of the holiday runs at midnight of a day late in the
        // season. This makes today that day and does what the alarm does.
        private static void HolidayToday(LiveEvent run)
        {
            HasSeasons(run);
            LiveEventSteps.AtHome(run);
            var game = run.Game;
            object manager = game.Get(HolidayManager);
            LiveEventSteps.Require(run, manager != null, "this town has no holidays");
            object season = run.Argument == null ? game.Get(CurrentSeason)
                : LiveEventSteps.Choose(run, "Season", null);
            game.Call(ClearHoliday, manager);
            game.Set(HolidaySeason, manager, season);
            game.Set(HolidayDate, manager, game.Call(Now, null));
            game.Call(SetHoliday, manager);
            LiveEventSteps.Require(run, game.Get(Holiday, manager) != null, "the game knows no holiday in " + season);
            game.Call(HolidayStarts, manager);
            run.Follow(null, () =>
            {
                object holiday = game.Get(Holiday, manager);
                return holiday == null ? run.End("the holiday is over") : holiday.GetType().Name + " is today";
            });
        }

        private static void TrickOrTreat(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            LiveEventSteps.Situations(run, "Situations.TrickOrTreatSituation",
                () => run.Game.Call(TrickOrTreaters, null), null);
        }

        private static void StartFire(LiveEvent run)
        {
            var game = run.Game;
            object at = game.Get(Floor, LiveEventSteps.Selected(run));
            game.Set(X, at, (float)game.Get(X, at) + 1);
            LiveEventSteps.Objects(run, Fire, () => game.Call(AddFire, null, at, false),
                "the game lets nothing burn at " + at + ", off the home lot or on a tile that cannot burn");
        }

        private static void Breakdown(LiveEvent run)
        {
            var game = run.Game;
            object actor = LiveEventSteps.Selected(run);
            foreach (object item in game.Objects(GameObject, LiveEventSteps.Id(run, LiveEventSteps.Home(run))))
            {
                object repair = Named(item.GetType().Name, run.Argument) ? game.Get(Repairable, item) : null;
                if (repair == null || game.Is(Broken, repair)
                    || run.Argument == null && !(bool)game.Call(ByHandyman, repair))
                    continue;
                LiveEventSteps.Interact(run, ForceBreak, item, actor);
                string name = item.GetType().Name;
                run.Follow(null, () => LiveEventSteps.IsDestroyed(run, item) ? run.End(name + " is gone")
                    : game.Is(Broken, repair) ? name + " is broken" : run.End(name + " is repaired"));
                return;
            }
            throw run.Refuse("the home lot has no unbroken object that can break"
                + (run.Argument == null ? "" : " with " + run.Argument + " in its class name"));
        }

        // Every word of the argument is in the name of the class.
        internal static bool Named(string type, string argument)
        {
            type = type.ToLowerInvariant();
            return argument == null || Array.TrueForAll(argument.ToLowerInvariant().Split('-', '_'), type.Contains);
        }

        private static void GiveBuff(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            object buff = LiveEventSteps.Choose(run, BuffNames, null);
            LiveEventSteps.Require(run, !LiveEventSteps.Has(run, sim, buff), game.Name(sim) + " has " + buff);
            game.Call(AddBuff, game.Get(LiveEventSteps.Buffs, sim), buff, "None");
            LiveEventSteps.Require(run, LiveEventSteps.Has(run, sim, buff),
                "the game did not give " + buff + " to " + game.Name(sim));
            run.Follow(() => new[] { sim }, () => LiveEventSteps.IsDestroyed(run, sim) ? run.End("the Sim is gone")
                : LiveEventSteps.Has(run, sim, buff) ? "has " + buff : run.End(buff + " is over"));
        }

        // As the game's own cheat on the mailbox does it.
        private static void Send(LiveEvent run, string kind)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), lot = LiveEventSteps.Home(run);
            var services = LiveGame.Items(game.Get(Services));
            var names = services.ConvertAll(item => game.Get(ServiceKind, item).ToString());
            names.RemoveAll(name => name == "FakeMetaAutonomy" || name == "Magician");
            if (kind == null)
                kind = LiveEventSteps.Choose(run, names, null);
            object service = services.Find(item => game.Get(ServiceKind, item).ToString() == kind);
            LiveEventSteps.Require(run, service != null, "this town has no service " + kind);
            // The mail and the newspaper of a new day are often on the way by themselves.
            bool coming = (bool)game.Call(Requested, service, lot) || (bool)game.Call(Assigned, service, lot);
            LiveEventSteps.Situations(run, "Services.ServiceSituation", () =>
            {
                if (coming)
                    return;
                if (kind == "Repoman")
                    game.Set(Delinquent, game.Get(Household, sim), 5000);
                game.Call(RequestService, service, lot, true, game.Guid(sim));
            }, () => (bool)game.Call(Requested, service, lot) ? kind + " is requested for the home lot"
                : (bool)game.Call(Assigned, service, lot) ? kind + " has a Sim for the home lot"
                // Some services answer only under a condition of their own.
                : run.End("the game took or kept no request for " + kind),
                item => ReferenceEquals(game.Get(ServiceOf, item), service)
                    && ReferenceEquals(game.Get(SituationLot, item), lot), coming);
        }

        // The game offers each cause only with its expansion and to its kind of Sim.
        private static void Die(LiveEvent run, string kind, object sim)
        {
            var game = run.Game;
            object who = game.Description(sim);
            string cause = kind ?? LiveEventSteps.Choose(run, DeathType, null).ToString();
            string pack = cause == "MummyCurse" ? "EP1" : cause == "Meteor" ? "EP2" : cause == "Thirst" ? "EP3"
                : cause == "HumanStatue" || cause == "WateryGrave" ? "EP6" : cause == "HauntingCurse" || cause == "Transmuted" || cause == "JellyBeanDeath" ? "EP7"
                : cause == "Freeze" ? "EP8" : cause == "BluntForceTrauma" || cause == "Ranting" ? "EP9"
                : cause == "Shark" || cause == "ScubaDrown" || cause == "MermaidDehydrated" ? "EP10"
                : cause == "Jetpack" || cause == "Causality" ? "EP11" : null;
            if (pack != null)
                LiveEventSteps.Pack(run, pack);
            LiveEventSteps.Require(run, cause != "None" && cause != "InvisibleSim" && cause != "Robot"
                && cause != "FutureUrnstoneHologram", cause + " is the look of a ghost, nobody dies of it");
            LiveEventSteps.Require(run, !game.Is(IsGhost, who), game.Name(sim) + " is a ghost");
            LiveEventSteps.Require(run, cause.StartsWith("PetOldAge") != game.Is(IsHuman, who),
                cause + " is not a death of this kind of Sim");
            LiveEventSteps.Require(run, cause != "Thirst" || game.Is(IsVampire, who), "Thirst takes only a vampire");
            LiveEventSteps.Require(run, cause != "MermaidDehydrated" || game.Is(IsMermaid, who),
                "MermaidDehydrated takes only a mermaid");
            LiveEventSteps.Require(run, (bool)game.Call(CanBeKilled, sim), game.Name(sim) + " cannot be killed: "
                + LiveDeath.Refusal(game.Type(Sim).Assembly, sim));
            LiveEventSteps.Require(run, (bool)game.Call(Kill, sim, cause), "Sim.Kill(" + cause + ") returned False");
            Dying(run, sim, who);
        }

        // Several deaths of one session need several Sims. The household comes first.
        private static void DieAnother(LiveEvent run)
        {
            var game = run.Game;
            object first = LiveEventSteps.Selected(run), lot = LiveEventSteps.Home(run);
            bool pet = (run.Argument ?? "").StartsWith("pet", StringComparison.OrdinalIgnoreCase);
            var sims = game.Family;
            sims.AddRange(LiveGame.Items(game.Get(LiveEventSteps.Actors)));
            object other = sims.Find(sim => !ReferenceEquals(sim, first)
                && ReferenceEquals(game.Get(LiveEventSteps.LotCurrent, sim), lot)
                && game.Is(IsHuman, game.Description(sim)) != pet && (bool)game.Call(CanBeKilled, sim));
            LiveEventSteps.Require(run, other != null, "nobody else on the home lot can be killed now");
            Die(run, null, other);
        }

        private static void Dying(LiveEvent run, object sim, object who)
        {
            var game = run.Game;
            bool died = false;
            run.Follow(() => new[] { sim }, () =>
            {
                bool dead = game.Is(IsDead, who);
                died |= dead;
                if (LiveEventSteps.IsDestroyed(run, sim) || game.Get(CreatedSim, who) == null)
                    return run.End((dead ? "dead of " + game.Get(DeathStyle, who) : "alive")
                        + ", the Sim is out of the world");
                bool queued = LiveEventSteps.Entries(game, sim).Exists(item => item.GetType().Name == "KillSim");
                if (died && !dead)
                    return run.End("saved from death");
                return (dead ? "dead of " + game.Get(DeathStyle, who) : "alive")
                    + (queued ? ", KillSim is in the queue" : ", KillSim is not in the queue");
            });
        }

        private static void RaiseGhost(LiveEvent run)
        {
            var game = run.Game;
            object grave = new List<object>(game.Objects(Urnstone)).Find(item =>
                game.Get(DeadSim, item) != null && game.Get(Ghost, item) == null);
            LiveEventSteps.Require(run, grave != null, "no urnstone in the world with a Sim whose ghost is not out");
            LiveEventSteps.Interact(run, SpawnGhost, grave, LiveEventSteps.Selected(run));
            LiveEventSteps.Require(run, game.Get(Ghost, grave) != null,
                "the game let no ghost out: enough ghosts are in the world or there is no place at the grave");
            run.Follow(() => new[] { game.Get(Ghost, grave) }, () => game.Get(Ghost, grave) == null
                ? run.End("the ghost is back in its grave") : "the ghost is out");
        }

        // As the game's own cheats do it: the party is five hours away, so the
        // invitations come first.
        private static void Party(LiveEvent run)
        {
            var game = run.Game;
            var names = new List<string>(Parties.Keys) { "neighbour" };
            string kind = LiveEventSteps.Choose(run, names, "neighbour");
            LiveEventSteps.Require(run, game.Get(RunningParty) == null, "neighbours have a party already");
            object at = game.Call(After, null, game.Call(Now, null), "Hours", 5f);
            LiveEventSteps.Situations(run, "Situations.NpcParty", () =>
            {
                LiveMember member;
                bool started = Parties.TryGetValue(kind, out member)
                    ? (bool)(((System.Reflection.MethodBase)game.Find(member)).GetParameters().Length == 1
                        ? game.Call(member, null, at) : game.Call(member, null, at, false))
                    : (bool)game.Call(NpcParty, null, at, "Everyday", "NpcParty");
                LiveEventSteps.Require(run, started, "the game found no host with enough guests for " + kind);
            }, null);
        }

        // What the phone does after the player chose the guests: the party of
        // the selected Sim begins in an hour, when the guests are called.
        private static void HouseParty(LiveEvent run, string kind, LiveMember create)
        {
            var game = run.Game;
            object host = LiveEventSteps.Selected(run), lot = LiveEventSteps.Home(run);
            int wanted = 6;
            LiveEventSteps.Require(run, run.Argument == null || int.TryParse(run.Argument, NumberStyles.None,
                CultureInfo.InvariantCulture, out wanted) && wanted > 0, "'" + run.Argument + "' is no number of guests");
            var guests = LiveGame.Items(game.Get(LiveEventSteps.Actors)).FindAll(sim =>
            {
                object who = game.Description(sim), home = game.Get(LiveEventSteps.LotHome, sim);
                return home != null && !ReferenceEquals(home, lot) && game.Is(IsHuman, who) && game.Is(YoungAdult, who);
            });
            LiveEventSteps.Require(run, guests.Count >= wanted, "only " + guests.Count + " such Sims are in the world");
            var invited = (IList)Activator.CreateInstance(game.Type("List<" + Description + ">"));
            foreach (object sim in guests.GetRange(0, wanted))
                invited.Add(game.Description(sim));
            LiveEventSteps.Situations(run, "Situations." + kind, () => game.Call(create, null, lot, host,
                invited, "Everyday", game.Call(After, null, game.Call(Now, null), "Hours", 1f)), null);
        }

        private static void BarBrawl(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP3");
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), lot = game.Get(LiveEventSteps.LotCurrent, sim);
            Predicate<object> grown = item => game.Is(IsHuman, game.Description(item))
                && game.Is(YoungAdult, game.Description(item));
            object other = LiveGame.Items(game.Get(LiveEventSteps.Actors)).Find(item => !ReferenceEquals(item, sim)
                && ReferenceEquals(game.Get(LiveEventSteps.LotCurrent, item), lot) && grown(item));
            LiveEventSteps.Require(run, grown(sim) && other != null, "no two grown Sims on the lot of the selected Sim");
            LiveEventSteps.Situations(run, "Situations.BarBrawlSituation", () => game.Call(Brawl, null, sim, other,
                game.Call(LiveEventSteps.NewPriority, null, "High"), true, false), null);
        }

        // Animals wait in pools as descriptions without a Sim in the world.
        internal static object Waiting(LiveEvent run, string pool)
        {
            return LiveGame.Items(run.Game.Call(PetsOf, null, pool))
                .Find(item => run.Game.Get(CreatedSim, item) == null);
        }

        private static void Stray(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP5");
            var game = run.Game;
            object lot = LiveEventSteps.Home(run);
            string kind = LiveEventSteps.Choose(run, new[] { "any", "cat", "dog" }, "any");
            object pet = (kind == "dog" ? null : Waiting(run, "StrayCat"))
                ?? (kind == "cat" ? null : Waiting(run, "StrayDog"));
            LiveEventSteps.Require(run, pet != null, "no stray of this kind waits in the town's pool");
            LiveEventSteps.Interactions(run, "PetSystems.StrayGoToLot",
                () => game.Call(SendStray, null, pet, lot, game.Get(StrayStays)));
        }

        private static void WildHorse(LiveEvent run)
        {
            object horse = LiveEventWorld.FromPool(run, "WildHorse");
            run.Game.Call(SpawnHorse, null, horse);
            InWorld(run, horse, "the horse is about to age, or no lot is good for it");
        }

        internal static void InWorld(LiveEvent run, object animal, string missing)
        {
            var game = run.Game;
            LiveEventSteps.Require(run, game.Get(CreatedSim, animal) != null, missing);
            run.Follow(() => new[] { game.Get(CreatedSim, animal) }, () => game.Get(CreatedSim, animal) == null
                ? run.End("it left the world") : "it is in the world");
        }

        private static void Unicorn(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP5");
            LiveEventSteps.AtHome(run);
            LiveEventSteps.Home(run);
            var pool = LiveGame.Items(run.Game.Call(PetsOf, null, "Unicorn"));
            LiveEventSteps.Require(run, pool.Count != 0, "the town's pool has no unicorn");
            LiveEventSteps.Require(run, run.Game.Get(CreatedSim, pool[0]) == null, "the unicorn is in the world already");
            run.Game.Call(SpawnUnicorn, null, true);
            InWorld(run, pool[0], "the game brought no unicorn");
        }

        // A spawner draws lots each time, so each of them gets ten attempts.
        private static void Spawn(LiveEvent run, string group)
        {
            var game = run.Game;
            var spawners = new List<object>(game.Objects("Abstracts.ObjectSpawner")).FindAll(item =>
                item.GetType().Name.ToLowerInvariant().StartsWith(group) && Named(item.GetType().Name, run.Argument));
            LiveEventSteps.Require(run, spawners.Count != 0, "the world has no such spawner");
            for (int attempt = 0; attempt < 10; attempt++)
                foreach (object spawner in spawners)
                {
                    var known = Things(game, spawner);
                    game.Call(TrySpawn, spawner);
                    object thing = Things(game, spawner).Find(item => !known.Contains(item));
                    if (thing == null)
                        continue;
                    string name = thing.GetType().Name + " from " + spawner.GetType().Name + " at "
                        + game.Get(Position, thing);
                    run.Follow(() => new[] { thing }, () => LiveEventSteps.IsDestroyed(run, thing)
                        ? run.End(name + " is gone") : name);
                    return;
                }
            throw run.Refuse(spawners.Count + " spawners made nothing in ten attempts each: the hour, the day, the town,"
                + " the chance or the limit of animals in the world");
        }

        private static List<object> Things(LiveGame game, object spawner)
        {
            return LiveGame.Items(((IDictionary)game.Get(Spawned, spawner)).Keys);
        }

        private static void Kraken(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP10");
            var game = run.Game;
            var boats = new List<object>(game.Objects("Objects.Vehicles.Boat")).FindAll(item => game.Is(InWorldNow, item)
                && !game.Is(Closed, item) && !game.Type("Objects.Vehicles.BoatTaxi").IsInstanceOfType(item));
            LiveEventSteps.Require(run, boats.Count != 0, "no boat in the world, apart from the taxi");
            // The game says nothing when it finds no place for the attack. A
            // boat it takes is closed for other interactions first.
            foreach (object boat in boats)
            {
                object attack = game.Call(NewAttack, null, boat);
                game.Call(KrakenAttack, null, attack);
                if (!game.Is(AttackSucceeded, attack) && !game.Is(Closed, boat))
                    continue;
                run.Follow(() => new[] { game.Get(Driver, boat) }, () =>
                    LiveEventSteps.IsDestroyed(run, boat) ? run.End("the boat is gone")
                    : game.Is(AttackSucceeded, attack) ? "the kraken took the boat"
                    : game.Is(Closed, boat) ? "the driver brings the boat to the place of the attack"
                    : run.End("the driver did not reach the place of the attack"));
                return;
            }
            throw run.Refuse("none of " + boats.Count
                + " boats lies in water deep enough or has a driver to bring it there");
        }

        private static void Mermaid(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP10");
            var game = run.Game;
            object lot = LiveGame.Items(game.Get(AllLots)).Find(item => game.Is(DivingLot, item));
            LiveEventSteps.Require(run, lot != null, "this town has no diving lot");
            object household = game.Get(MermaidHousehold);
            LiveEventSteps.Require(run, household != null, "this town has no household of mermaids");
            game.Call(RequestMermaid, null, lot, 100f);
            object id = LiveEventSteps.Id(run, lot);
            LiveEventSteps.Require(run, ((IDictionary)game.Get(MermaidRequests)).Contains(id),
                "the game took no request for the diving lot");
            bool came = false;
            Func<List<object>> there = () => LiveGame.Items(game.Get(Members, household))
                .ConvertAll(item => game.Get(CreatedSim, item))
                .FindAll(sim => sim != null && ReferenceEquals(game.Get(LiveEventSteps.LotCurrent, sim), lot));
            run.Follow(there, () =>
            {
                int count = there().Count;
                came |= count != 0;
                return count == 0 && came ? run.End("the mermaids left the diving lot")
                    : count == 0 ? "a mermaid is requested for the diving lot" : count + " mermaids on the diving lot";
            });
        }

        private static void Shark(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP10");
            object sim = LiveEventSteps.Selected(run);
            object shark = new List<object>(run.Game.Objects("Objects.MarineLife.Shark")).Find(item =>
                ReferenceEquals(run.Game.Get(LiveEventSteps.LotCurrent, item),
                    run.Game.Get(LiveEventSteps.LotCurrent, sim)));
            LiveEventSteps.Require(run, shark != null, "no shark on the lot of the selected Sim");
            LiveEventSteps.Interact(run, SharkAttack, shark, sim);
            Dying(run, sim, run.Game.Description(sim));
        }

        // The game's alarms have no names, so the method an alarm calls names
        // it. The first one due rings within a minute.
        private static void RingAlarm(LiveEvent run)
        {
            var game = run.Game;
            var managers = LiveGame.Items(game.Get(AllLots)).ConvertAll(lot => game.Get(AlarmsOfLot, lot));
            managers.Insert(0, game.Get(TownAlarms));
            string wanted = LiveEventSteps.Plain(run.Argument ?? ""), name = null;
            var names = new SortedDictionary<string, bool>();
            var asked = new HashSet<object>();
            object manager = null, handle = null;
            long first = long.MaxValue;
            foreach (object item in managers)
            {
                // A lot without alarms of its own gives those of the town.
                if (item == null || !asked.Add(item))
                    continue;
                foreach (DictionaryEntry entry in (IDictionary)game.Get(Timers, item))
                {
                    // The game moves only the first time of an alarm.
                    var times = LiveGame.Items(entry.Value);
                    var call = times.Count == 0 ? null : game.Get(CallBack, times[0]) as Delegate;
                    if (call == null)
                        continue;
                    names[call.Method.Name] = true;
                    long due = (long)game.Get(Ticks, game.Get(RingsAt, times[0]));
                    if (due >= first || wanted != LiveEventSteps.Plain(call.Method.Name)
                        && wanted != LiveEventSteps.Plain(call.Method.DeclaringType.Name + call.Method.Name))
                        continue;
                    first = due;
                    manager = item;
                    handle = entry.Key;
                    name = call.Method.DeclaringType.Name + "." + call.Method.Name;
                }
            }
            LiveEventSteps.Require(run, manager != null, "no alarm calls " + (run.Argument ?? "nothing")
                + "; the alarms call " + string.Join(", ", new List<string>(names.Keys).ToArray()));
            float left = (float)game.Call(TimeLeft, manager, handle, "Minutes");
            game.Call(SetAlarm, manager, handle, 0f, "Minutes");
            run.Follow(null, () => run.End(name + " is called now, not in "
                + left.ToString("0", CultureInfo.InvariantCulture) + " minutes"));
        }

        // The game takes the moodlet away with its next look at the times.
        private static void EndBuff(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), buff = LiveEventSteps.Choose(run, BuffNames, null);
            object item = game.Call(BuffOf, game.Get(LiveEventSteps.Buffs, sim), buff);
            LiveEventSteps.Require(run, item != null, game.Name(sim) + " has no " + buff);
            LiveEventSteps.Require(run, (float)game.Get(BuffTime, item) != -1f && !game.Is(BuffWaits, item),
                buff + " has no end of its own now");
            game.Set(BuffTime, item, 0f);
            run.Follow(() => new[] { sim }, () => LiveEventSteps.IsDestroyed(run, sim) ? run.End("the Sim is gone")
                : LiveEventSteps.Has(run, sim, buff) ? "has " + buff : run.End(buff + " is over"));
        }

        private static void Illness(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), health = game.Get(HealthOf, game.Description(sim));
            LiveEventSteps.Require(run, health != null, "the Sim has no health of its own");
            object germy = game.Get(Germy), none = game.Get(NoAlarm);
            LiveEventSteps.Require(run, game.Get(Incubation, health).Equals(none) && !LiveEventSteps.Has(run, sim, germy),
                game.Name(sim) + " is sick already");
            game.Call(GetSick, health);
            LiveEventSteps.Require(run, !game.Get(Incubation, health).Equals(none),
                "the game did not infect " + game.Name(sim));
            run.Follow(() => new[] { sim }, () => LiveEventSteps.IsDestroyed(run, sim) ? run.End("the Sim is gone")
                : LiveEventSteps.Has(run, sim, germy) ? "sick (Germy)"
                : !game.Get(Incubation, health).Equals(none) ? "infected, not sick yet" : run.End("well again"));
        }

        private static void Pregnancy(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            object interaction = game.Get(GetPregnant);
            var partners = game.Family;
            partners.AddRange(LiveGame.Items(game.Get(LiveEventSteps.Actors)));
            string answer = "no unrelated grown Sim is in the world";
            foreach (object partner in partners)
            {
                object self = game.Description(sim), other = game.Description(partner);
                if (ReferenceEquals(partner, sim) || !game.Is(IsHuman, other) || !game.Is(YoungAdult, other)
                    || !game.Is(IsHuman, self) || !game.Is(YoungAdult, self) || (bool)game.Call(Related, sim, partner))
                    continue;
                if (LiveEventSteps.TryInteract(run, interaction, partner, sim, null, out answer) == null)
                    continue;
                object mother = game.Get(PregnancyOf, self) != null ? sim : partner;
                Expecting(run, mother, new[] { sim, partner });
                return;
            }
            throw run.Refuse("no grown partner for " + game.Name(sim) + ": " + answer);
        }

        private static void Expecting(LiveEvent run, object mother, object[] parents)
        {
            var game = run.Game;
            object who = game.Description(mother);
            LiveEventSteps.Require(run, game.Get(PregnancyOf, who) != null, "the game began no pregnancy");
            run.Follow(() => parents, () =>
            {
                object pregnancy = game.Get(PregnancyOf, who);
                return pregnancy == null ? run.End(game.Name(who) + " is not pregnant any more, the household has "
                    + game.Family.Count + " Sims in the world")
                    : game.Name(who) + " is in hour " + game.Get(PregnancyHour, pregnancy) + " of the pregnancy";
            });
        }

        // The game's own switch lets the remaining hours pass at once, but asks for the number first.
        private static void Birth(LiveEvent run)
        {
            var game = run.Game;
            object mother = game.Family.Find(sim => game.Get(PregnancyOf, game.Description(sim)) != null);
            LiveEventSteps.Require(run, mother != null, "nobody in the household is pregnant");
            object who = game.Description(mother), pregnancy = game.Get(PregnancyOf, who);
            int hours = (int)game.Get(game.Is(IsHuman, who) ? PregnancyHours : PetHours);
            for (int hour = (int)game.Get(PregnancyHour, pregnancy); hour < hours; hour++)
                game.Call(NextHour, pregnancy);
            LiveEventSteps.Require(run, game.Get(PregnancyOf, who) == null
                || (int)game.Get(PregnancyHour, pregnancy) >= hours, "no hour of a pregnancy passes in this town");
            Expecting(run, mother, new[] { mother });
        }

        private static void Birthday(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), who = game.Description(sim), age = game.Get(Age, who);
            LiveEventSteps.Interact(run, AgeUp, sim, sim);
            run.Follow(() => new[] { sim }, () => LiveEventSteps.IsDestroyed(run, sim) ? run.End("the Sim is gone")
                : game.Get(Age, who).Equals(age) ? "is still " + age
                : run.End("was " + age + ", is " + game.Get(Age, who)));
        }

        private static void Job(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            object work = LiveEventSteps.Choose(run, "Careers.OccupationNames", "Business");
            object place = game.Call(Workplace, null, game.Description(sim), work);
            LiveEventSteps.Require(run, place != null, "the town has no workplace for " + work);
            LiveEventSteps.Require(run, (bool)game.Call(TakeJob, sim, game.Call(NewJob, null, place, false, false)),
                "the game gives no such work");
            run.Follow(() => new[] { sim }, () => run.End("works in " + work));
        }

        private static void AtWork(LiveEvent run, LiveMember choose, string what)
        {
            var game = run.Game;
            object first = LiveEventSteps.Selected(run);
            var family = game.Family;
            family.Remove(first);
            family.Insert(0, first);
            string answer = null;
            // The selected Sim, or the next of the household with such work.
            foreach (object sim in family)
            {
                object career = game.Get(Occupation, sim);
                if (!game.Type(Career).IsInstanceOfType(career))
                {
                    answer = answer ?? game.Name(sim) + " has no career or school of that kind";
                    continue;
                }
                object chosen = game.Call(choose, game.Get(EventsOf, career));
                if (chosen == null)
                {
                    answer = career.GetType().Name + " has no " + what + " that is available now";
                    continue;
                }
                game.Call(RunCareerEvent, chosen, career);
                run.Follow(() => new[] { sim }, () => run.End(career.GetType().Name + " ran " + chosen.GetType().Name));
                return;
            }
            throw run.Refuse(answer);
        }

        private static List<string> Opportunities(LiveGame game, object sim)
        {
            return LiveGame.Items(game.Get(ActiveOpportunities, game.Get(OpportunitiesOf, sim)))
                .ConvertAll(item => game.Get(OpportunityName, item).ToString());
        }

        // Without a name the phone rings with one of the game's choice.
        private static void Opportunity(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            LiveEventSteps.Require(run, game.Get(OpportunitiesOf, sim) != null, game.Name(sim) + " can have none");
            var known = Opportunities(game, sim);
            if (run.Argument == null)
            {
                LiveEventSteps.Interact(run, OpportunityCall, sim, sim);
            }
            else
            {
                object name = LiveEventSteps.Choose(run, "Opportunities.OpportunityNames", null);
                object opportunity = game.Call(OpportunityOf, null, name);
                LiveEventSteps.Require(run, opportunity != null, "this game has no data for " + name);
                LiveEventSteps.Require(run, (bool)game.Call(AddOpportunity, null, sim, opportunity, false),
                    "the game did not give " + name + " to " + game.Name(sim));
            }
            string taken = null;
            run.Follow(() => new[] { sim }, () =>
            {
                var added = Opportunities(game, sim).FindAll(item => !known.Contains(item));
                if (added.Count == 0)
                    return taken == null ? "the call is placed, no new opportunity yet" : run.End(taken + " is over");
                return taken = string.Join(", ", added.ToArray());
            });
        }

        // Any debug interaction of an object, by its name without the prefix.
        // Some of them ask in a window of their own.
        private static void ObjectEvent(LiveEvent run)
        {
            var game = run.Game;
            object actor = LiveEventSteps.Selected(run);
            var names = new SortedDictionary<string, bool>();
            string answer = null;
            foreach (object item in game.Objects(GameObject, LiveEventSteps.Id(run, LiveEventSteps.Home(run))))
            {
                object found = Activator.CreateInstance(game.Type("List<Interactions.InteractionDefinition>"));
                game.Call(DebugInteractions, item, found);
                foreach (object definition in LiveGame.Items(found))
                {
                    string name = LiveEventSteps.Owner(definition);
                    name = name.StartsWith("DEBUG_", StringComparison.OrdinalIgnoreCase) ? name.Substring(6) : name;
                    names[name] = true;
                    if (run.Argument == null || LiveEventSteps.Plain(name) != LiveEventSteps.Plain(run.Argument))
                        continue;
                    if (LiveEventSteps.TryInteract(run, definition, item, actor, null, out answer) == null)
                        continue;
                    string text = name + " ran on " + game.Name(item);
                    run.Follow(null, () => run.End(text));
                    return;
                }
            }
            throw run.Refuse(answer ?? "the home lot offers " + string.Join(", ", new List<string>(names.Keys).ToArray()));
        }

        // One action of the town's story, chosen by the game among all households but the player's.
        private static void TownStory(LiveEvent run)
        {
            var game = run.Game;
            object service = game.Get(StoryService);
            LiveEventSteps.Require(run, service != null, "the town has no story service");
            string key = LiveEventSteps.Choose(run, (IEnumerable<string>)((IDictionary)game.Get(StoryKinds, service)).Keys,
                null);
            object action = game.Call(NewStory, null, game.Call(NewStoryRequest, null, key));
            LiveEventSteps.Require(run, action != null, "the town's tuning has no action " + key);
            LiveEventSteps.Require(run, (bool)game.Call(StoryValid, action),
                key + " found nobody in the town it fits");
            var chosen = Chosen(game, action);
            game.Call(RunStory, action);
            run.Follow(() => chosen, () => run.End(action + " was carried out"));
        }

        // Every action keeps the Sims and households it chose in fields of its
        // own class, as identifiers or as objects.
        private static List<object> Chosen(LiveGame game, object action)
        {
            var found = new List<object>();
            var fields = action.GetType().GetFields(System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic);
            foreach (var field in fields)
            {
                object value = field.GetValue(action);
                if (value is ulong && (ulong)value != 0)
                    value = game.Call(SimOfId, null, value) ?? game.Call(HouseholdOfId, null, value);
                if (game.Type(Description).IsInstanceOfType(value))
                    found.Add(value);
                else if (game.Type("CAS.Household").IsInstanceOfType(value))
                    found.AddRange(LiveGame.Items(game.Get(Members, value)));
            }
            return found;
        }

        // edit, new, dresser or mirror, and the seconds to stay: edit-30.
        // Without them the player closes the editor.
        private static void EditSim(LiveEvent run)
        {
            var game = run.Game;
            string kind = run.Argument ?? "edit";
            int cut = kind.IndexOf('-'), stay = 0;
            bool known = cut < 0 || int.TryParse(kind.Substring(cut + 1), NumberStyles.None, CultureInfo.InvariantCulture,
                out stay) && stay > 0;
            kind = (cut < 0 ? kind : kind.Substring(0, cut)).ToLowerInvariant();
            LiveEventSteps.Require(run, known && Array.IndexOf(new[] { "edit", "new", "dresser", "mirror" }, kind) >= 0,
                "'" + run.Argument + "' is unknown; known are edit, new, dresser, mirror, each with -<seconds> to leave again");
            LiveEventSteps.Require(run, StateName(game) == "LiveMode", "the game is in " + (StateName(game) ?? "no state"));
            object edited = kind == "new" ? null : LoadEditor(run, kind);
            bool furniture = kind == "dresser" || kind == "mirror";
            string wanted = kind == "dresser" ? "CASDresserMode" : kind == "mirror" ? "CASMirrorMode" : "CASFullMode";
            game.Call(kind == "dresser" ? ToDresser : kind == "mirror" ? ToMirror : ToFullEditor, null);
            LiveEventSteps.Require(run, game.Get(NextState).ToString() == wanted, "the game did not go to " + wanted);

            bool entered = false, asked = false, finishing = false, finished = false;
            double? opened = null;
            run.FollowFrames(() =>
            {
                string now = StateName(game);
                if (now != wanted)
                {
                    if (now == null || !entered)
                        return "the game goes to " + game.Get(NextState);
                    // The screen that ends the editor unlocks the speed. It
                    // does not open while the game's dialogs are off.
                    bool locked = !game.Is(DialogsOn);
                    if (!finished && (locked || furniture))
                    {
                        if (!finishing)
                            run.InTask(() =>
                            {
                                if (locked)
                                    game.Call(UnlockSpeed, null);
                                // The last act at a mirror or a dresser. The
                                // cheat leaves the portraits as they are.
                                if (furniture)
                                    game.Call(TakePortraits, game.Get(HudOf, game.Get(UiModels)), game.Guid(edited));
                                finished = true;
                            });
                        finishing = true;
                        return "the game is in " + now + " again and "
                            + (locked ? "its speed is locked" : "its portraits are taken anew");
                    }
                    return run.End("the game is in " + now + " again");
                }
                entered = true;
                if (asked)
                    return wanted + " is asked to close";
                object panels = game.Get(EditorPanels);
                if ((bool)game.Call(EditorLoads, null) || game.Get(PanelKind, game.Get(OpenPanel, panels)).ToString() == "None")
                    return wanted + (opened == null ? " is loading" : " is closing");
                double time = realSeconds();
                opened = opened ?? time;
                if (stay == 0 || time - opened.Value < stay || (bool)game.Call(EditorBusy, game.Call(EditorLogic, null)))
                    return wanted + " is open";
                asked = true;
                run.InTask(() => LeaveEditor(game, panels));
                return wanted + " is asked to close";
            });
        }

        // As the cheat on a Sim, the mirror and the dresser do it.
        private static object LoadEditor(LiveEvent run, string kind)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), who = game.Description(sim), outfit = game.Get(Outfit, sim);
            LiveEventSteps.Require(run, !game.Is(IsBot, who), game.Name(sim) + " is a bot, which has an editor of its own");
            LiveEventSteps.Require(run, !game.Is(IsBaby, who), game.Name(sim) + " is a baby");
            LiveEventSteps.Require(run, !game.Is(Expects, who) && !game.Is(ShowsPregnancy, who),
                game.Name(sim) + " is pregnant");
            if (kind == "edit")
                LiveEventSteps.Require(run, !game.Is(IsHuman, who) || Array.IndexOf(new[] { "Everyday", "Formalwear",
                    "Sleepwear", "Swimwear", "Athletic", "Outerwear" }, outfit.ToString()) >= 0,
                    game.Name(sim) + " wears " + outfit + ", which the game does not edit");
            else
                LiveEventSteps.Require(run, game.Is(IsHuman, who), game.Name(sim) + " is an animal, which uses neither");
            object editor = game.Call(EditorLogic, null);
            game.Call(LoadEdited, editor, who, outfit, 0);
            game.Set(EditsCopy, editor, true);
            return sim;
        }

        // What the close button does after the player's yes: nothing is saved.
        private static void LeaveEditor(LiveGame game, object panels)
        {
            game.Call(AllowCamera, panels, false);
            game.Call(DropChanges, game.Call(EditorLogic, null));
            game.Call(ShowPanel, panels, game.Get(NoPanel));
        }

        // Null while the game stands between two states.
        internal static string StateName(LiveGame game)
        {
            object state = game.Call(SubState, null);
            return state == null ? null
                : Enum.ToObject(game.Type("InWorldState+SubState"), game.Get(StateId, state)).ToString();
        }
    }
}
