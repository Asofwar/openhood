using System;
using System.Collections.Generic;
using System.Globalization;

namespace OpenHood.Compat
{
    // Events the game has no single call for: it draws lots for them, or they
    // need something the home lot does not have. An event brings what is
    // missing and forces the lot; what then happens is the game's own work.
    internal static class LiveEventWorld
    {
        private const string Sim = "Actors.Sim";
        private const string Seasons = "Seasons.SeasonsManager";
        private const string Pools = "PetSystems.PetPoolManager";
        private const string PoolType = "PetSystems.PetPoolType";
        private const string PoolRules = "PetSystems.PetPoolConfig";
        private const string Description = "CAS.SimDescription";
        private const string Motives = "Autonomy.Motives";
        private const string Commodity = "Autonomy.CommodityKind";
        private const string Role = "Roles.Role";
        private const string RoleType = Role + "+RoleType";
        private const string Animal = "Roles.NPCAnimal";
        private const string GameObject = "Abstracts.GameObject";
        private const string Target = "Interfaces.IGameObject";
        private const string Lab = "Objects.HobbiesSkills.ChemistryLab";
        private const string Bench = "Objects.HobbiesSkills.Inventing.InventionWorkbench";
        private const string Inventing = "Skills.InventingSkill";
        private const string Relations = "Socializing.Relationship";
        private const string Gnomes = "Utilities.EvilMagicGnomeUtil";
        private const string Teleport = "Core.Terrain+TeleportMeHere";

        // Weather and temperature.
        private static readonly LiveMember Rain = LiveMember.Method(Seasons, "ForceRequestRainWithIntensity",
            "PrecipitationIntensity", "Single");
        private static readonly LiveMember Snow = LiveMember.Method(Seasons, "ForceRequestSnowWithIntensity",
            "PrecipitationIntensity", "Single");
        private static readonly LiveMember ForceWeather = LiveMember.Method(Seasons, "ForceRequestWeather",
            "Weather", "Single");
        private static readonly LiveMember CurrentWeather = LiveMember.Value(Seasons, "CurrentWeather");
        private static readonly LiveMember RainbowSeen = LiveMember.Method(Seasons,
            "ThereIsAPrettyPrettyRainbowInTheSky");
        private static readonly LiveMember Override = LiveMember.Method(Seasons, "Debug_SetTemperatureOverride", "Single");
        private static readonly LiveMember AddFlag = LiveMember.Method(Seasons, "Debug_AddFlags",
            "Seasons.SeasonsDebugFlag");
        private static readonly LiveMember RemoveFlag = LiveMember.Method(Seasons, "Debug_RemoveFlags",
            "Seasons.SeasonsDebugFlag");
        private static readonly LiveMember MotivesOf = LiveMember.Value(Sim, "Motives");
        private static readonly LiveMember Motive = LiveMember.Method(Motives, "GetValue", Commodity);
        private static readonly LiveMember SetMotive = LiveMember.Method(Motives, "SetValue", Commodity, "Single");
        private static readonly LiveMember FrozenSolid = LiveMember.Method("ActorSystems.SimTemperature",
            "IsFrozenSolid", Sim);
        private static readonly LiveMember Now = LiveMember.Method("Utilities.SimClock", "CurrentTime");
        private static readonly LiveMember Ticks = LiveMember.Value("Utilities.DateAndTime", "Ticks");
        private static readonly LiveMember After = LiveMember.Method("Utilities.SimClock", "Add",
            "Utilities.DateAndTime", "Utilities.TimeUnit", "Single");

        // Places.
        private static readonly LiveMember Outside = LiveMember.Value(GameObject, "IsOutside");
        private static readonly LiveMember Position = LiveMember.Value(GameObject, "Position");
        private static readonly LiveMember Near = LiveMember.Method("GlobalFunctions", "FindGoodLocationNearby",
            Target, "&Vector3", "&Vector3");
        private static readonly LiveMember DivingLot = LiveMember.Value("Core.Lot", "IsDivingLot");
        private static readonly LiveMember Forward = LiveMember.Value(GameObject, "ForwardVector");
        private static readonly LiveMember TeleportTo = LiveMember.Value(Teleport, "Singleton");
        private static readonly LiveMember Reserve = LiveMember.Method(Teleport, "SetAndReserveDestination", "Vector3");
        private static readonly LiveMember TerrainOf = LiveMember.Value("Core.Terrain", "Singleton");
        private static readonly LiveMember NewKey = LiveMember.Constructor("ResourceKey", "UInt64", "UInt32", "UInt32");
        private static readonly LiveMember NewObject = LiveMember.Method("GlobalFunctions", "CreateObjectOutOfWorld",
            "ResourceKey");
        private static readonly LiveMember NewSearch = LiveMember.Constructor("World+FindGoodLocationParams", "Vector3");
        private static readonly LiveMember Room = LiveMember.Value("World+FindGoodLocationParams", "RequiredRoomID");
        private static readonly LiveMember Place = LiveMember.Method("GlobalFunctions", "PlaceAtGoodLocation",
            Target, "World+FindGoodLocationParams", "Boolean");
        private static readonly LiveMember ToWorld = LiveMember.Method(GameObject, "AddToWorld");

        // Animals of the wild.
        private static readonly LiveMember RulesOf = LiveMember.Method(Pools, "GetPetPoolConfig", PoolType);
        private static readonly LiveMember Allowed = LiveMember.Method(PoolRules, "IsWorldAllowed", "WorldType", "WorldName");
        private static readonly LiveMember TownType = LiveMember.Method("GameUtils", "GetCurrentWorldType");
        private static readonly LiveMember Town = LiveMember.Method("GameUtils", "GetCurrentWorld");
        private static readonly LiveMember CreatePet = LiveMember.Method(Pools, "CreatePetByType", PoolType);
        private static readonly LiveMember AddPet = LiveMember.Method(Pools, "AddPet", PoolType, Description);
        private static readonly LiveMember RoleOf = LiveMember.Value(Description, "AssignedRole");
        private static readonly LiveMember DataOf = LiveMember.Method("Roles.RoleData", "GetDataForCurrentWorld",
            RoleType, "Boolean");
        private static readonly LiveMember NewRole = LiveMember.Method(Role, "CreateRole", "Roles.RoleData",
            Description, "Interfaces.IRoleGiver");
        private static readonly LiveMember Roles = LiveMember.Value("Roles.RoleManager", "sRoleManager");
        private static readonly LiveMember AddRole = LiveMember.Method("Roles.RoleManager", "AddRole", Role);
        private static readonly LiveMember GoesTo = LiveMember.Method(Role, "UpdateFulfillingLot", "UInt64");
        private static readonly LiveMember Stays = LiveMember.Value(Animal, "mLengthToStayOnCurrentLot");
        private static readonly LiveMember GoToLot = LiveMember.Method(Animal, "PushGoToLotInteraction", "Core.Lot");

        // Accidents.
        private static readonly LiveMember Mix = LiveMember.Value(Lab + "+DiscoverPotion", "Singleton");
        private static readonly LiveMember MixFails = LiveMember.Value(Lab + "+DiscoverPotion", "kChanceForDiscoverFail");
        private static readonly LiveMember Invent = LiveMember.Value(Bench + "+Invent", "Singleton");
        private static readonly LiveMember InventFire = LiveMember.Value(Bench, "kInventNumTicketsFire");
        private static readonly LiveMember InventShock = LiveMember.Value(Bench, "kInventNumTicketsElectrocution");
        private static readonly LiveMember AddScrap = LiveMember.Method("Objects.HobbiesSkills.Inventing.Scrap",
            "CreateAndAddToInventory", GameObject, "Int32", "Boolean");
        private static readonly LiveMember Expects = LiveMember.Value(Description, "IsPregnant");
        private static readonly LiveMember CanDetonate = LiveMember.Method(Inventing, "IsDetonateable", GameObject);
        private static readonly LiveMember Detonate = LiveMember.Method(Inventing, "DetonateObject", GameObject);
        private static readonly LiveMember Charred = LiveMember.Value(GameObject, "Charred");

        // The mail of an enemy and the time portal.
        private static readonly LiveMember MailChance = LiveMember.Value(Gnomes, "kDailyChancePerEnemyToGetEvilGnomeInMail");
        private static readonly LiveMember SendGnome = LiveMember.Method(Gnomes, "TryToMailEvilGnome");
        private static readonly LiveMember RelationOf = LiveMember.Method(Relations, "Get", Sim, Sim, "Boolean");
        private static readonly LiveMember AreEnemies = LiveMember.Method(Relations, "AreEnemies");
        private static readonly LiveMember ChangeRelation = LiveMember.Method(Relations, "ForceChangeState",
            "Controller.LongTermRelationshipTypes");
        private const string Portal = "Objects.Miscellaneous.TimePortal";
        private static readonly LiveMember MayOpen = LiveMember.Value(Portal, "CanRunIntroSpawn");
        private static readonly LiveMember OpenPortal = LiveMember.Method(Portal, "TrySpawnTimePortal");
        private static readonly LiveMember NamedObject = LiveMember.Method("GlobalFunctions", "CreateObjectOutOfWorld",
            "String", "ProductVersion");
        private static readonly LiveMember Summon = LiveMember.Value(Portal + "+SummonTimeTraveler", "Singleton");

        // The town: police, fame, roles and a trip.
        private const string Kegger = "Situations.JuiceKeggerParty";
        private const string Follower = "Roles.RolePaparazzi+FollowCelebrity";
        private static readonly LiveMember CallPolice = LiveMember.Method(Kegger, "MakePoliceShowUp", "Boolean");
        private static readonly LiveMember InBuilding = LiveMember.Value(Sim, "RabbitHoleCurrent");
        private static readonly LiveMember ArrestSim = LiveMember.Method("Situations.SimArrestSituation", "Create",
            "Core.Lot", Sim, "Abstracts.RabbitHole");
        private static readonly LiveMember FameOf = LiveMember.Value(Description, "CelebrityManager");
        private static readonly LiveMember SetFame = LiveMember.Method("CelebritySystem.CelebrityManager",
            "ForceSetLevel", "UInt32");
        private static readonly LiveMember Fame = LiveMember.Value("CelebritySystem.CelebrityManager", "Level");
        private static readonly LiveMember FollowFame = LiveMember.Value(Follower, "Singleton");
        private static readonly LiveMember RolesOf = LiveMember.Method("Roles.RoleManager", "GetRolesOfType", RoleType);
        private static readonly LiveMember ActiveRole = LiveMember.Value(Role, "IsActive");
        private static readonly LiveMember InRole = LiveMember.Value(Role, "SimInRole");
        private static readonly LiveMember FillRoles = LiveMember.Value("Roles.RoleManager", "sForceSimulate");
        private static readonly LiveMember LotKind = LiveMember.Value("Core.Lot", "CommercialLotSubType");
        private static readonly LiveMember Entry = LiveMember.Method("Core.Lot", "EntryPoint");
        private static readonly LiveMember Lots = LiveMember.Value("Core.LotManager", "AllLots");

        // The kind and the intensity: snow-heavy is a blizzard.
        internal static bool Storm(LiveEvent run, out object wanted)
        {
            wanted = null;
            var parts = (run.Argument ?? "").ToLowerInvariant().Split('-');
            string strength = parts.Length != 2 ? null
                : Array.Find(new[] { "Light", "Moderate", "Heavy" }, name => name.ToLowerInvariant() == parts[1]);
            if (strength == null || parts[0] != "rain" && parts[0] != "snow")
                return false;
            wanted = Enum.Parse(run.Game.Type("Weather"), parts[0], true);
            run.Game.Call(parts[0] == "rain" ? Rain : Snow, null, strength, 3f);
            return true;
        }

        // After rain the game draws lots for a rainbow. After this rain it never does.
        internal static void Rainbow(LiveEvent run)
        {
            var game = run.Game;
            game.Call(ForceWeather, null, "RevivingSprinkle", 1f);
            bool rained = false, seen = false;
            run.Follow(null, () =>
            {
                string now = game.Get(CurrentWeather).ToString();
                rained |= now == "RevivingSprinkle";
                if (!rained || now == "RevivingSprinkle")
                    return rained ? "it rains before the rainbow" : "the weather is " + now + ", rain is requested";
                if ((bool)game.Call(RainbowSeen, null))
                {
                    seen = true;
                    return "a rainbow is in the sky";
                }
                return run.End(seen ? "the rainbow is gone" : "the rain ended without a rainbow");
            });
        }

        // Ten game hours outside bring a Sim to its limit. This Sim has most
        // of them behind it.
        internal static void Temperature(LiveEvent run)
        {
            var game = run.Game;
            bool cold = LiveEventSteps.Choose(run, new[] { "cold", "heat" }, "cold") == "cold";
            object sim = game.Family.Find(item => game.Is(Outside, item));
            LiveEventSteps.Require(run, sim != null, "no Sim of the household is outside");
            game.Call(Override, null, cold ? 0f : 110f);
            game.Call(AddFlag, null, "TemperatureOverride");
            game.Call(SetMotive, game.Get(MotivesOf, sim), "Temperature", cold ? -90f : 90f);
            long until = (long)game.Get(Ticks, game.Call(After, null, game.Call(Now, null), "Hours", 6f));
            run.Follow(() => new[] { sim }, () =>
            {
                bool gone = LiveEventSteps.IsDestroyed(run, sim);
                if (gone || (long)game.Get(Ticks, game.Call(Now, null)) >= until)
                {
                    game.Call(RemoveFlag, null, "TemperatureOverride");
                    return run.End(gone ? "the Sim is gone" : "the town has its own temperature again");
                }
                object value = game.Call(Motive, game.Get(MotivesOf, sim), "Temperature");
                string has = "";
                foreach (string buff in new[] { "Frostbitten", "Sunburnt", "Suntanned", "OnFire" })
                    if (LiveEventSteps.Has(run, sim, Enum.Parse(game.Type("ActorSystems.BuffNames"), buff)))
                        has += ", has " + buff;
                // The motive moves all the time, so tens are enough.
                return "the Sim is at " + (int)((float)value / 10) * 10 + " of 100" + has
                    + ((bool)game.Call(FrozenSolid, null, sim) ? ", is frozen solid" : "");
            });
        }

        // Lightning, a meteor and the weather want a Sim without a roof.
        internal static void GoOutside(LiveEvent run)
        {
            var game = run.Game;
            object mailbox = LiveEventTable.Mailbox(run);
            var sims = game.Family.FindAll(sim => !game.Is(Outside, sim));
            LiveEventSteps.Require(run, sims.Count != 0, "the household is outside already");
            LiveEventSteps.Interactions(run, Teleport, () =>
            {
                foreach (object sim in sims)
                {
                    var place = new[] { sim, game.Get(Position, mailbox), game.Get(Forward, mailbox) };
                    if (!(bool)game.Call(Near, null, place))
                        continue;
                    object go = LiveEventSteps.Create(run, game.Get(TeleportTo), game.Get(TerrainOf), sim);
                    game.Call(Reserve, go, place[1]);
                    LiveEventSteps.Enqueue(run, go, sim);
                }
            });
        }

        // The game draws lots for it every hour of the party. The police then
        // come in half an hour.
        internal static void PartyPolice(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP9");
            object party = LiveEventSteps.Situation(run, Kegger);
            LiveEventSteps.Require(run, party != null, "no juice party goes on");
            LiveEventSteps.Situations(run, "Situations.PoliceBreakJuiceKeggerPartySituation",
                () => run.Game.Call(CallPolice, party, true),
                () => LiveEventSteps.Situation(run, Kegger) == party ? "the police are called"
                    : run.End("the party ended before the police came"));
        }

        // The police only take a Sim out of a building, so without the selected
        // Sim inside one it is any other Sim that is.
        internal static void Arrest(LiveEvent run)
        {
            var game = run.Game;
            object selected = LiveEventSteps.Selected(run);
            var sims = LiveGame.Items(game.Get(LiveEventSteps.Actors));
            sims.Insert(0, selected);
            object sim = sims.Find(item => game.Get(InBuilding, item) != null);
            LiveEventSteps.Require(run, sim != null, "no Sim is inside such a building");
            object building = game.Get(InBuilding, sim);
            LiveEventSteps.Situations(run, "Situations.SimArrestSituation", () => game.Call(ArrestSim, null,
                game.Get(LiveEventSteps.LotCurrent, building), sim, building), null);
        }

        internal static void Celebrity(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP3");
            var game = run.Game;
            uint level = 3;
            LiveEventSteps.Require(run, run.Argument == null || uint.TryParse(run.Argument, NumberStyles.None,
                CultureInfo.InvariantCulture, out level) && level <= 5, "'" + run.Argument + "' is no level from 0 to 5");
            object sim = LiveEventSteps.Selected(run), fame = game.Get(FameOf, game.Description(sim));
            LiveEventSteps.Require(run, fame != null, game.Name(sim) + " has no fame to change");
            game.Call(SetFame, fame, level);
            LiveEventSteps.Require(run, (uint)game.Get(Fame, fame) == level,
                "the game does not let " + game.Name(sim) + " be famous");
            run.Follow(() => new[] { sim }, () => run.End("the Sim has " + level + " stars"));
        }

        // What a paparazzo does by itself when it picks the lot of a famous Sim.
        internal static void Paparazzi(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP3");
            object sim = LiveEventSteps.Selected(run), paparazzo = Filled(run, "Paparazzi").Find(item => true);
            LiveEventSteps.Require(run, paparazzo != null, "no paparazzo is in the world");
            LiveEventSteps.Interactions(run, Follower,
                () => LiveEventSteps.Interact(run, FollowFame, sim, paparazzo));
        }

        private static List<object> Filled(LiveEvent run, object kind)
        {
            var game = run.Game;
            return LiveGame.Items(game.Call(RolesOf, null, kind))
                .FindAll(role => game.Is(ActiveRole, role) && game.Get(InRole, role) != null)
                .ConvertAll(role => game.Get(InRole, role));
        }

        // The game fills its roles every two hours. Now it does so at once.
        internal static void FillRole(LiveEvent run)
        {
            var game = run.Game;
            object kind = LiveEventSteps.Choose(run, RoleType, "Tourist");
            LiveEventSteps.Require(run, game.Call(DataOf, null, kind, true) != null, "this town has no role of a " + kind);
            game.Set(FillRoles, null, true);
            long until = (long)game.Get(Ticks, game.Call(After, null, game.Call(Now, null), "Hours", 6f));
            run.Follow(() => Filled(run, kind), () =>
            {
                int count = Filled(run, kind).Count;
                string state = count == 0 ? "no " + kind + " is in the world" : count + " " + kind + " in the world";
                return (long)game.Get(Ticks, game.Call(Now, null)) >= until ? run.End(state) : state;
            });
        }

        // Festivals, bars and the sea are not on the home lot.
        internal static void Go(LiveEvent run)
        {
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            var lots = new Dictionary<string, object>();
            foreach (object lot in LiveGame.Items(game.Get(Lots)))
            {
                string kind = game.Get(LotKind, lot).ToString();
                if (kind != "kCommercialUndefined" && !lots.ContainsKey(kind.Substring(1)))
                    lots.Add(kind.Substring(1), lot);
            }
            LiveEventSteps.Require(run, lots.Count != 0, "the town has no community lot");
            object chosen = lots[LiveEventSteps.Choose(run, lots.Keys, null)];
            if (game.Is(DivingLot, chosen))
            {
                LiveEventSea.Dive(run, chosen);
                return;
            }
            LiveEventSteps.Interactions(run, Teleport, () =>
            {
                object go = LiveEventSteps.Create(run, game.Get(TeleportTo), game.Get(TerrainOf), sim);
                var place = new[] { sim, game.Call(Entry, chosen), game.Get(Forward, sim) };
                LiveEventSteps.Require(run, (bool)game.Call(Near, null, place), "no room at the entry of the lot");
                game.Call(Reserve, go, place[1]);
                LiveEventSteps.Enqueue(run, go, sim);
            });
        }

        // A pool fills in turn, one animal in half an hour, and those of the
        // wild come last. An empty one gets its animal now, as the game makes it.
        internal static object FromPool(LiveEvent run, string pool)
        {
            LiveEventSteps.Pack(run, "EP5");
            var game = run.Game;
            object waiting = LiveEventTable.Waiting(run, pool);
            if (waiting != null)
                return waiting;
            object rules = game.Call(RulesOf, null, pool);
            LiveEventSteps.Require(run, rules != null
                && (bool)game.Call(Allowed, rules, game.Call(TownType, null), game.Call(Town, null)),
                "the game keeps no " + pool + " in this town");
            object pet = game.Call(CreatePet, null, pool);
            LiveEventSteps.Require(run, pet != null && (bool)game.Call(AddPet, null, pool, pet),
                "the game made no " + pool);
            return pet;
        }

        // A deer or a raccoon walks the town at the hours of its role. This one
        // comes at once and to the home lot first.
        internal static void Wildlife(LiveEvent run)
        {
            var game = run.Game;
            string kind = LiveEventSteps.Choose(run, new[] { "Deer", "Raccoon" }, "Deer");
            object lot = LiveEventSteps.Home(run), animal = FromPool(run, "NPC" + kind);
            LiveEventSteps.Require(run, game.Get(RoleOf, animal) == null, "the " + kind + " has its role already");
            object data = game.Call(DataOf, null, kind, true);
            LiveEventSteps.Require(run, data != null, "this town has no role of a " + kind);
            object role = game.Call(NewRole, null, data, animal, null);
            game.Call(AddRole, game.Get(Roles), role);
            game.Call(GoesTo, role, LiveEventSteps.Id(run, lot));
            game.Set(Stays, role, 180f);
            game.Call(GoToLot, role, lot);
            LiveEventTable.InWorld(run, animal, "the game brought no " + kind);
        }

        // The keys of the catalog. Any other object has <group>-<instance>.
        private static readonly Dictionary<string, ulong[]> Things = new Dictionary<string, ulong[]>
        {
            { "gnome", new ulong[] { 0, 0x58B } },
            { "evil-gnome", new ulong[] { 0x78000000, 0x98B012 } },
            { "chemistry-lab", new ulong[] { 0x38000000, 0x98A49D } },
            { "workbench", new ulong[] { 0x18000000, 0x989CC8 } }
        };

        internal static void PlaceObject(LiveEvent run)
        {
            ulong[] key;
            string wanted = run.Argument ?? "";
            if (!Things.TryGetValue(wanted.ToLowerInvariant(), out key))
            {
                var parts = wanted.Split('-');
                key = new ulong[2];
                LiveEventSteps.Require(run, parts.Length == 2
                    && ulong.TryParse(parts[0], NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out key[0])
                    && ulong.TryParse(parts[1], NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out key[1])
                    && key[0] <= uint.MaxValue, "'" + wanted + "' is unknown; known are "
                    + string.Join(", ", new List<string>(Things.Keys).ToArray()) + " and <group>-<instance> of the catalog");
            }
            object thing = Put(run, key);
            string name = run.Game.Name(thing) + " stands at " + run.Game.Get(Position, thing);
            run.Follow(null, () => run.End(name));
        }

        // At the mailbox, where the camera finds it.
        private static object Put(LiveEvent run, ulong[] key)
        {
            var game = run.Game;
            return Put(run, game.Call(NewObject, null, game.Call(NewKey, null, key[1], 0x319E4F1Du, (uint)key[0])));
        }

        private static object Put(LiveEvent run, object thing)
        {
            var game = run.Game;
            object search = game.Call(NewSearch, null, game.Get(Position, LiveEventTable.Mailbox(run)));
            game.Set(Room, search, 0);
            LiveEventSteps.Require(run, game.Type(GameObject).IsInstanceOfType(thing), "the game made no such object");
            LiveEventSteps.Require(run, (bool)game.Call(Place, null, thing, search, true),
                "no place for the object at the mailbox");
            game.Call(ToWorld, thing);
            return thing;
        }

        // The chance is forced only while the Sim is at it.
        internal static void Accident(LiveEvent run)
        {
            var game = run.Game;
            string kind = LiveEventSteps.Choose(run, new[] { "chemistry", "inventing", "inventing-shock" }, "chemistry");
            bool lab = kind == "chemistry";
            LiveEventSteps.Pack(run, lab ? "EP7" : "EP2");
            object sim = LiveEventSteps.Selected(run);
            LiveEventSteps.Require(run, kind != "inventing" || !game.Is(Expects, game.Description(sim)),
                "the game keeps a pregnant Sim out of this fire");
            LiveMember chance = lab ? MixFails : kind == "inventing" ? InventFire : InventShock;
            object own = game.Get(chance);
            int certain = lab ? 1000 : 1000000;
            // An accident that still runs holds the chance. Its value is not the game's own.
            LiveEventSteps.Require(run, lab ? !own.Equals(certain) : !Array.Exists((int[])own, item => item == certain),
                "the accident before it has not ended");
            string type = lab ? Lab : Bench;
            object thing = new List<object>(game.Objects(type, LiveEventSteps.Id(run, LiveEventSteps.Home(run))))
                .Find(item => true) ?? Put(run, Things[lab ? "chemistry-lab" : "workbench"]);
            if (!lab)
                game.Call(AddScrap, null, sim, 10, false);
            LiveEventSteps.Interactions(run, type + (lab ? "+DiscoverPotion" : "+Invent"), () =>
            {
                LiveEventSteps.Interact(run, lab ? Mix : Invent, thing, sim);
                object forced = certain;
                if (!lab)
                {
                    var tickets = (int[])((int[])own).Clone();
                    for (int i = 0; i < tickets.Length; i++)
                        tickets[i] = certain;
                    forced = tickets;
                }
                game.Set(chance, null, forced);
            }, () => game.Set(chance, null, own));
        }

        internal static void Explosion(LiveEvent run)
        {
            var game = run.Game;
            object thing = new List<object>(game.Objects(GameObject, LiveEventSteps.Id(run, LiveEventSteps.Home(run))))
                .Find(item => LiveEventTable.Named(item.GetType().Name, run.Argument)
                    && game.Call(CanDetonate, null, item).ToString() == "CanDetonate");
            LiveEventSteps.Require(run, thing != null, "the home lot has no such object the game would detonate");
            string name = game.Name(thing);
            LiveEventSteps.Require(run, (bool)game.Call(Detonate, null, thing), "the game does not detonate " + name);
            run.Follow(null, () => LiveEventSteps.IsDestroyed(run, thing) ? run.End(name + " is blown up")
                : game.Is(Charred, thing) ? run.End(name + " is charred, a Sim used it") : name + " is about to explode");
        }

        // The game looks once a day. Without an enemy nobody would send it, so
        // the household gets one.
        internal static void EvilGnome(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP8");
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            var others = LiveGame.Items(game.Get(LiveEventSteps.Actors)).FindAll(item => !game.Family.Contains(item));
            Predicate<object> enemy = item =>
            {
                object relation = game.Call(RelationOf, null, sim, item, false);
                return relation != null && (bool)game.Call(AreEnemies, relation);
            };
            object from = others.Find(enemy);
            if (from == null)
            {
                foreach (object other in others)
                {
                    game.Call(ChangeRelation, game.Call(RelationOf, null, sim, other, true), "Enemy");
                    if (!enemy(other))
                        continue;
                    from = other;
                    break;
                }
                LiveEventSteps.Require(run, from != null, "nobody in the world can be an enemy of " + game.Name(sim));
            }
            object own = game.Get(MailChance);
            game.Set(MailChance, null, 1f);
            try
            {
                LiveEventSteps.Objects(run, "Interfaces.IMagicGnomeEvil", () => game.Call(SendGnome, null),
                    "the game sent no gnome: the household has one or no mailbox", ", " + game.Name(from) + " is the enemy");
            }
            finally
            {
                game.Set(MailChance, null, own);
            }
        }

        internal static void TimePortal(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP11");
            LiveEventSteps.Require(run, HomePortal(run) == null, "the home lot has a time portal");
            LiveEventSteps.Require(run, (bool)run.Game.Get(MayOpen), "the game does not let the first portal come yet:"
                + " the introduction of the mascot is not over, a tutorial runs or this is no home town");
            LiveEventSteps.Objects(run, Portal, () => run.Game.Call(OpenPortal, null),
                "the game found no place for the portal and gave it to the household");
        }

        private static object HomePortal(LiveEvent run)
        {
            return new List<object>(run.Game.Objects(Portal, LiveEventSteps.Id(run, LiveEventSteps.Home(run))))
                .Find(item => true);
        }

        // The game takes a request for the traveler only from a portal. Without
        // one at home the game's own portal is put at the mailbox.
        internal static void TimeTraveler(LiveEvent run)
        {
            LiveEventSteps.Pack(run, "EP11");
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), portal = HomePortal(run)
                ?? Put(run, game.Call(NamedObject, null, "portal", "EP11")), opens = null;
            LiveEventSteps.Situations(run, "Services.TimeTravelerSituation",
                () => opens = LiveEventSteps.Interact(run, Summon, portal, sim),
                () => LiveEventSteps.Entries(game, sim).Contains(opens) ? game.Name(sim) + " opens the portal"
                    : run.End("nobody came"));
        }
    }
}
