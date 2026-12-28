using System.Collections.Generic;

namespace OpenHood.Compat
{
    // Events under and on the sea. Few towns have a diver or a boat over deep
    // water when a session begins, so an event first brings one there.
    internal static class LiveEventSea
    {
        private const string Pack = "EP10";
        private const string Object = "Interfaces.IGameObject";
        private const string GameObject = "Abstracts.GameObject";
        private const string Marine = "Abstracts.MarineLifeBase";
        private const string Boat = "Objects.Vehicles.Boat";
        private const string Attack = "Controllers.KrakenAttackParams";
        private const string Teleport = "Core.Terrain+TeleportMeHere";
        private const string Skill = "Skills.Skill";
        private const string Skills = "Skills.SkillManager";
        private const string Search = "World+FindGoodLocationParams";
        private const string DeepPlace = "FindGoodLocationOnWorldAtCustomDepth";

        // A place to dive and what the game asks of a diver.
        private static readonly LiveMember Middle = LiveMember.Method("Core.Lot", "GetCenterPosition");
        private static readonly LiveMember Position = LiveMember.Value(GameObject, "Position");
        private static readonly LiveMember Forward = LiveMember.Value(GameObject, "ForwardVector");
        private static readonly LiveMember OnLevel = LiveMember.Method("GlobalFunctions", "FindGoodLocationNearbyOnLevel",
            Object, "Int32", "&Vector3", "&Vector3", "FindGoodLocationBooleans");
        private static readonly LiveMember TeleportTo = LiveMember.Value(Teleport, "Singleton");
        private static readonly LiveMember TerrainOf = LiveMember.Value("Core.Terrain", "Singleton");
        private static readonly LiveMember Reserve = LiveMember.Method(Teleport, "SetAndReserveDestination", "Vector3");
        private static readonly LiveMember SkillsOf = LiveMember.Value("Actors.Sim", "SkillManager");
        private static readonly LiveMember Learn = LiveMember.Method(Skills, "AddElement", "Skills.SkillNames");
        private static readonly LiveMember LevelOf = LiveMember.Value(Skill, "SkillLevel");
        private static readonly LiveMember LevelUp = LiveMember.Method(Skill, "ForceSkillLevelUp", "Int32");
        private static readonly LiveMember LevelNeeded = LiveMember.Value("Core.Lot", "RequiredDivingLevel");
        private static readonly LiveMember StartDive = LiveMember.Value("Scuba.ScubaDive", "Singleton");
        private static readonly LiveMember MayDive = LiveMember.Method("Scuba.ScubaDiving", "ScubaTest",
            "Actors.Sim", "Core.Lot");
        private static readonly LiveMember PostureOf = LiveMember.Value("Actors.Sim", "Posture");

        private static readonly LiveMember NewShark = LiveMember.Method(Marine, "MakeRandomShark");
        private static readonly LiveMember PlaceShark = LiveMember.Method(Marine, "TryToPlaceAndFadeIn", GameObject);
        private static readonly LiveMember Destroy = LiveMember.Method(GameObject, "Destroy");
        private static readonly LiveMember SharkAttack = LiveMember.Value(
            "Objects.MarineLife.Shark+DEBUG_AttackAndKillMySim", "Singleton");

        private static readonly LiveMember InWorld = LiveMember.Value(GameObject, "InWorld");
        private static readonly LiveMember Closed = LiveMember.Value(GameObject, "InteractionsDisabled");
        private static readonly LiveMember Driver = LiveMember.Value(Boat, "Driver");
        private static readonly LiveMember NewAttack = LiveMember.Constructor(Attack, "Interfaces.IBoat");
        private static readonly LiveMember Send = LiveMember.Method("Controllers.KrakenManager",
            "KrakenAttackOneShot", "Object");
        private static readonly LiveMember Succeeded = LiveMember.Value(Attack, "AttackSucceeded");
        private static readonly LiveMember NamedObject = LiveMember.Method("GlobalFunctions", "CreateObjectOutOfWorld",
            "String", "ProductVersion");
        private static readonly LiveMember NewSearch = LiveMember.Constructor(Search, "Vector3");
        private static readonly LiveMember Deep = LiveMember.Method("GlobalFunctions", DeepPlace, Object, Search,
            "Single", "Single", "&Vector3", "&Vector3");
        private static readonly LiveMember Free = LiveMember.Method(GameObject, "UnParent");
        private static readonly LiveMember MoveTo = LiveMember.Method(GameObject, "SetPosition", "Vector3");
        private static readonly LiveMember Turn = LiveMember.Method(GameObject, "SetForward", "Vector3");
        private static readonly LiveMember LookAt = LiveMember.Method("Core.Camera", "FocusOnGivenPosition",
            "Vector3", "Single");

        // The entry of a diving lot lies on the water. A visitor goes to the
        // bottom at once and dives from there with the game's own interaction.
        // Its menu offers that only at the surface. The game too starts it
        // without the menu when a swimmer arrives.
        internal static void Dive(LiveEvent run, object lot)
        {
            LiveEventSteps.Pack(run, Pack);
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            var place = new[] { sim, 0, game.Call(Middle, lot), game.Get(Forward, sim), "AllowOnSlopes, AllowInSea" };
            LiveEventSteps.Require(run, (bool)game.Call(OnLevel, null, place), "no room on the bottom of the diving lot");
            LiveEventSteps.Require(run, (bool)game.Call(MayDive, null, sim, lot), "this Sim may not dive");
            object skill = game.Call(Learn, game.Get(SkillsOf, sim), "ScubaDiving");
            int needed = (int)game.Get(LevelNeeded, lot);
            LiveEventSteps.Require(run, skill != null
                && ((int)game.Get(LevelOf, skill) >= needed || (bool)game.Call(LevelUp, skill, needed)),
                "the Sim cannot learn to dive");
            object go = LiveEventSteps.Create(run, game.Get(TeleportTo), game.Get(TerrainOf), sim);
            game.Call(Reserve, go, place[2]);
            LiveEventSteps.Enqueue(run, go, sim);
            object dive = null;
            bool asked = false, below = false;
            run.Follow(() => new[] { sim }, () =>
            {
                if (IsDiving(run, sim))
                {
                    below = true;
                    return "dives on the lot, skill " + game.Get(LevelOf, skill);
                }
                if (below)
                    return run.End("came up");
                var queue = LiveEventSteps.Entries(game, sim);
                if (queue.Contains(go))
                    return "goes to the diving lot";
                if (!asked)
                {
                    asked = true;
                    run.InTask(() =>
                    {
                        dive = LiveEventSteps.Create(run, game.Get(StartDive), sim, sim);
                        LiveEventSteps.Enqueue(run, dive, sim);
                    });
                }
                return dive == null || queue.Contains(dive) ? "is about to dive" : run.End("the dive ended before it began");
            });
        }

        private static bool IsDiving(LiveEvent run, object sim)
        {
            object posture = run.Game.Get(PostureOf, sim);
            return posture != null && run.Game.Type("Scuba.ScubaDiving").IsInstanceOfType(posture);
        }

        // Without a shark on the lot one comes as when a mermaid calls it.
        internal static object Shark(LiveEvent run)
        {
            LiveEventSteps.Pack(run, Pack);
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run), lot = game.Get(LiveEventSteps.LotCurrent, sim);
            object shark = new List<object>(game.Objects("Objects.MarineLife.Shark")).Find(item =>
                ReferenceEquals(game.Get(LiveEventSteps.LotCurrent, item), lot));
            if (shark == null)
            {
                LiveEventSteps.Require(run, IsDiving(run, sim), "the selected Sim does not dive");
                shark = game.Call(NewShark, null);
                LiveEventSteps.Require(run, shark != null, "the game made no shark");
                if (!(bool)game.Call(PlaceShark, shark, sim))
                {
                    game.Call(Destroy, shark);
                    throw run.Refuse("no room for a shark near the diver");
                }
            }
            LiveEventSteps.Interact(run, SharkAttack, shark, sim);
            return sim;
        }

        internal static void Kraken(LiveEvent run)
        {
            LiveEventSteps.Pack(run, Pack);
            var game = run.Game;
            var boats = new List<object>(game.Objects(Boat)).FindAll(item => game.Is(InWorld, item)
                && !game.Is(Closed, item) && !game.Type("Objects.Vehicles.BoatTaxi").IsInstanceOfType(item));
            LiveEventSteps.Require(run, boats.Count != 0, "no boat in the world, apart from the taxi");
            foreach (object boat in boats)
                if (Attacks(run, boat, ""))
                    return;
            // A driver could bring the boat to deep water, an empty one is put there.
            object empty = boats.Find(item => game.Get(Driver, item) == null);
            if (empty != null && ToDeepWater(run, empty) && Attacks(run, empty, " in the deep water it was put on"))
                return;
            throw run.Refuse("no deep water was found for any of " + boats.Count + " boats");
        }

        // The game says nothing when it finds no place for the attack. A boat
        // it takes is closed for other interactions first.
        private static bool Attacks(LiveEvent run, object boat, string where)
        {
            var game = run.Game;
            object attack = game.Call(NewAttack, null, boat);
            game.Call(Send, null, attack);
            if (!game.Is(Succeeded, attack) && !game.Is(Closed, boat))
                return false;
            run.Follow(() => new[] { game.Get(Driver, boat) }, () =>
                LiveEventSteps.IsDestroyed(run, boat) ? run.End("the boat is gone")
                : game.Is(Succeeded, attack) ? "the kraken took the boat" + where
                : game.Is(Closed, boat) ? "the driver brings the boat to the place of the attack"
                : run.End("the driver did not reach the place of the attack"));
            return true;
        }

        // The attack wants the boat exactly where its own search ends, so the
        // boat goes to a place from which the search does not move any more.
        private static bool ToDeepWater(LiveEvent run, object boat)
        {
            var game = run.Game;
            object jig = game.Call(NamedObject, null, "kraken_jig", Pack);
            object from = game.Get(Position, boat);
            bool found = false;
            for (int i = 0; i < 4 && !found; i++)
            {
                var place = new[] { jig, game.Call(NewSearch, null, from), 3f, 999f, null, null };
                if (!(bool)game.Call(Deep, null, place))
                    break;
                found = from.Equals(place[4]);
                from = place[4];
                if (!found)
                    continue;
                game.Call(Free, boat);
                game.Call(MoveTo, boat, from);
                game.Call(Turn, boat, place[5]);
                game.Call(LookAt, null, from, 1f);
            }
            game.Call(Destroy, jig);
            return found;
        }
    }
}
