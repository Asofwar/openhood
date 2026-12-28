using System;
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
        private const string GoAndDive = "Scuba.GoHereAndScubaDive";
        private const string Skill = "Skills.Skill";
        private const string Skills = "Skills.SkillManager";
        private const string Search = "World+FindGoodLocationParams";
        private const string DeepPlace = "FindGoodLocationOnWorldAtCustomDepth";
        private const int CameraLooks = 8;

        // A place to dive and what the game asks of a diver.
        private static readonly LiveMember Middle = LiveMember.Method("Core.Lot", "GetCenterPosition");
        private static readonly LiveMember Entry = LiveMember.Method("Core.Lot", "EntryPoint");
        private static readonly LiveMember Outside = LiveMember.Method("Core.LotManager", "FindPlaceOutsideLot",
            "Core.Lot", "&UInt32", "&Vector3");
        private static readonly LiveMember Position = LiveMember.Value(GameObject, "Position");
        private static readonly LiveMember LevelHeight = LiveMember.Method("World", "GetLevelHeight",
            "Single", "Single", "Int32");
        private static readonly LiveMember Point = LiveMember.Constructor("Vector3", "Single", "Single", "Single");
        private static readonly LiveMember PointX = LiveMember.Value("Vector3", "x");
        private static readonly LiveMember PointY = LiveMember.Value("Vector3", "y");
        private static readonly LiveMember PointZ = LiveMember.Value("Vector3", "z");
        private static readonly LiveMember TeleportTo = LiveMember.Value(Teleport, "Singleton");
        private static readonly LiveMember TerrainOf = LiveMember.Value("Core.Terrain", "Singleton");
        private static readonly LiveMember Reserve = LiveMember.Method(Teleport, "SetAndReserveDestination", "Vector3");
        private static readonly LiveMember SkillsOf = LiveMember.Value("Actors.Sim", "SkillManager");
        private static readonly LiveMember Learn = LiveMember.Method(Skills, "AddElement", "Skills.SkillNames");
        private static readonly LiveMember LevelOf = LiveMember.Value(Skill, "SkillLevel");
        private static readonly LiveMember LevelUp = LiveMember.Method(Skill, "ForceSkillLevelUp", "Int32");
        private static readonly LiveMember LevelNeeded = LiveMember.Value("Core.Lot", "RequiredDivingLevel");
        private static readonly LiveMember StartDive = LiveMember.Value(GoAndDive, "Singleton");
        private static readonly LiveMember Head = LiveMember.Method(GoAndDive, "SetDestination", "Vector3");
        private static readonly LiveMember HitOf = LiveMember.Value(GoAndDive, "Hit");
        private static readonly LiveMember NewHit = LiveMember.Constructor("GameObjectHit", "GameObjectHitType");
        private static readonly LiveMember HitPoint = LiveMember.Value("GameObjectHit", "mPoint");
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

        // A visitor starts where a mermaid of the game appears, outside the lot,
        // and swims and dives as the game sends her.
        internal static void Dive(LiveEvent run, object lot)
        {
            LiveEventSteps.Pack(run, Pack);
            var game = run.Game;
            object sim = LiveEventSteps.Selected(run);
            LiveEventSteps.Require(run, (bool)game.Call(MayDive, null, sim, lot), "this Sim may not dive");
            object skill = game.Call(Learn, game.Get(SkillsOf, sim), "ScubaDiving");
            int needed = (int)game.Get(LevelNeeded, lot);
            LiveEventSteps.Require(run, skill != null
                && ((int)game.Get(LevelOf, skill) >= needed || (bool)game.Call(LevelUp, skill, needed)),
                "the Sim cannot learn to dive");
            var outside = new[] { lot, 0u, game.Call(Entry, lot) };
            game.Call(Outside, null, outside);
            object go = LiveEventSteps.Create(run, game.Get(TeleportTo), game.Get(TerrainOf), sim);
            game.Call(Reserve, go, outside[2]);
            LiveEventSteps.Enqueue(run, go, sim);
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
                    run.InTask(() => LiveEventSteps.Enqueue(run, DiveAt(run, sim, lot), sim));
                    return "swims to the middle of the diving lot";
                }
                return queue.Count != 0 ? "swims to the middle of the diving lot" : run.End("the dive ended before it began");
            });
        }

        // The game tests the point under the mouse, here the middle of the lot.
        private static object DiveAt(LiveEvent run, object sim, object lot)
        {
            var game = run.Game;
            object middle = game.Call(Middle, lot);
            float x = (float)game.Get(PointX, middle), z = (float)game.Get(PointZ, middle);
            middle = game.Call(Point, null, x, (float)game.Call(LevelHeight, null, x, z, 1), z);
            object dive = LiveEventSteps.Create(run, game.Get(StartDive), game.Get(TerrainOf), sim);
            game.Call(Head, dive, middle);
            object hit = game.Call(NewHit, null, "WaterSea");
            game.Set(HitPoint, hit, middle);
            game.Set(HitOf, dive, hit);
            return dive;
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
            if (empty != null && ToDeepWater(run, empty))
            {
                AttackInView(run, empty);
                return;
            }
            throw run.Refuse("no deep water was found for any of " + boats.Count + " boats");
        }

        // The attack is over in three game minutes, so the camera gets there first.
        private static void AttackInView(LiveEvent run, object boat)
        {
            int looks = 0;
            run.Follow(() => new[] { boat }, () =>
            {
                if (++looks == CameraLooks)
                    run.InTask(() => LiveEventSteps.Require(run,
                        Attacks(run, boat, " in the deep water it was put on"), "the deep water is not free any more"));
                return "the boat waits in deep water";
            });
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
            run.Follow(() => new[] { game.Get(Driver, boat) ?? boat }, () =>
                LiveEventSteps.IsDestroyed(run, boat) ? run.End("the boat is gone")
                : game.Is(Succeeded, attack) ? "the kraken took the boat" + where
                : game.Is(Closed, boat) ? "the driver brings the boat to the place of the attack"
                : run.End("the driver did not reach the place of the attack"));
            return true;
        }

        // The search of the game stays near its start and a boat lies at a
        // pier, so it begins at the boat and then in wider and wider rings.
        private static bool ToDeepWater(LiveEvent run, object boat)
        {
            var game = run.Game;
            object jig = game.Call(NamedObject, null, "kraken_jig", Pack);
            object at = game.Get(Position, boat);
            float x = (float)game.Get(PointX, at), y = (float)game.Get(PointY, at), z = (float)game.Get(PointZ, at);
            bool found = Settles(run, boat, jig, at);
            for (int ring = 32; ring <= 512 && !found; ring *= 2)
                for (int i = 0; i < 8 && !found; i++)
                    found = Settles(run, boat, jig, game.Call(Point, null, x + ring * (float)Math.Cos(i * Math.PI / 4),
                        y, z + ring * (float)Math.Sin(i * Math.PI / 4)));
            game.Call(Destroy, jig);
            return found;
        }

        // The attack wants the boat exactly where its own search ends, so the
        // boat goes to a place from which the search does not move any more.
        private static bool Settles(LiveEvent run, object boat, object jig, object from)
        {
            var game = run.Game;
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
            return found;
        }
    }
}
