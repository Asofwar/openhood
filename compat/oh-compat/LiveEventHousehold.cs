using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;

namespace OpenHood.Compat
{
    // The choice of a household, as the buttons of the game's own panels make
    // it: the menu, a house of the town, its card and the play button.
    internal static class LiveEventHousehold
    {
        private const string Choice = "GameEntry.PlayFlowController";
        private const string InTown = "GameEntry.PlayFlowInWorldFlow";
        private const string Map = "PlayFlowModel";
        private const string Saved = "GameEntry.IExportBinContents";

        private static readonly LiveMember Controller = LiveMember.Value(Choice, "Singleton");
        private static readonly LiveMember CurrentFlow = LiveMember.Value(Choice, "mCurrentFlow");
        private static readonly LiveMember MenuFlow = LiveMember.Value(Choice, "MenuFlow");
        private static readonly LiveMember InTownFlow = LiveMember.Value(Choice, "InWorldFlow");
        private static readonly LiveMember OpenFlow = LiveMember.Method(Choice, "ActivateFlow", Choice + "+IFlow");
        private static readonly LiveMember ChooseLot = LiveMember.Method(Choice, "MaptagSelected", "UInt64",
            "GameEntry.MaptagTypes", "Vector2");
        private static readonly LiveMember Navigate = LiveMember.Method(Choice, "OnNavigation",
            Choice + "+NavigationType");
        private static readonly LiveMember Moving = LiveMember.Value(Choice, "IsHouseholdZooping");
        private static readonly LiveMember Accept = LiveMember.Method(InTown, "HouseholdSelectApproved",
            "GameEntry.UIBinInfo");
        private static readonly LiveMember InTownStep = LiveMember.Value(InTown, "mCurrSubState");
        private static readonly LiveMember MapModel = LiveMember.Value(Map, "Singleton");
        private static readonly LiveMember ChosenLot = LiveMember.Value(Map, "SelectedLotId");
        private static readonly LiveMember Validity = LiveMember.Method(Map, "GetLotValidity", "UInt64");
        private static readonly LiveMember Bin = LiveMember.Value("BinModel", "Singleton");
        private static readonly LiveMember LotCard = LiveMember.Method("BinModel", "GetLotInfo", "UInt64");
        private static readonly LiveMember LibraryFlow = LiveMember.Value(Choice, "ImportFlow");
        private static readonly LiveMember AcceptSaved = LiveMember.Method("GameEntry.PlayFlowImportFlow",
            "HouseholdSelectApproved", Saved);
        private static readonly LiveMember Library = LiveMember.Value("BinModel", "ExportBinContents");
        private static readonly LiveMember SavedLot = LiveMember.Value(Saved, "LotId");
        private static readonly LiveMember SavedName = LiveMember.Value(Saved, "HouseholdName");
        private static readonly LiveMember Funds = LiveMember.Value(Saved, "HouseholdFunds");
        private static readonly LiveMember HasPeople = LiveMember.Method(Saved, "HasHumanSims");
        private static readonly LiveMember BuyHouse = LiveMember.Method(Map, "PlayBinHousehold", Saved, "UInt64", "Boolean");
        private static readonly LiveMember IsHome = LiveMember.Value("Core.Lot", "IsResidentialLot");
        private static readonly LiveMember IsWorld = LiveMember.Value("Core.Lot", "IsWorldLot");
        private static readonly LiveMember Price = LiveMember.Method("Core.Lot", "GetUnfurnishedCost");
        private static readonly LiveMember IsEmpty = LiveMember.Method("World", "LotIsEmpty", "UInt64");
        private static readonly LiveMember Lots = LiveMember.Value("Core.LotManager", "AllLots");
        private static readonly LiveMember StaysInHouse =
            LiveMember.Method("Abstracts.GameObject", "StaysAfterEvict");
        private static readonly LiveMember Resident = LiveMember.Value("Core.Lot", "Household");
        private static readonly LiveMember FamilyName = LiveMember.Value("CAS.Household", "Name");
        private static readonly LiveMember Active = LiveMember.Value("CAS.Household", "ActiveHousehold");

        // The menu opens after the flight over the town.
        internal static bool IsMenuOpen(LiveGame game)
        {
            if (LiveEventTable.StateName(game) != "PlayFlow")
                return false;
            object controller = game.Get(Controller);
            object flow = controller == null ? null : game.Get(CurrentFlow, controller);
            return flow != null && ReferenceEquals(flow, game.Get(MenuFlow, controller));
        }

        // The argument is a lot, a name with '-' for a space, or nothing for
        // the first household that the game offers.
        internal static void PlayExisting(LiveEvent run)
        {
            var game = run.Game;
            object controller = game.Get(Controller), map = game.Get(MapModel), flow = game.Get(InTownFlow, controller);
            game.Call(OpenFlow, controller, flow);
            ulong lot = FindLot(run, map);
            object family = null;
            foreach (object candidate in GameLots(game))
                if ((ulong)game.Get(LiveEventSteps.LotId, candidate) == lot)
                    family = game.Get(Resident, candidate);
            string title = "household " + game.Get(FamilyName, family) + " on lot " + lot.ToString("X16");
            game.Call(ChooseLot, controller, lot, "AvailableHousehold", Activator.CreateInstance(game.Type("Vector2")));
            LiveEventSteps.Require(run, (ulong)game.Get(ChosenLot, map) == lot, "the game does not select " + title);

            int step = 0;
            run.FollowFrames(() =>
            {
                string now = LiveEventTable.StateName(game);
                if (now == "LiveMode" && ReferenceEquals(game.Get(Active), family))
                    return run.End(title + " is played");
                if (now != "PlayFlow")
                    return title + ": the game is in " + (now ?? "no state");
                // The first look comes from the task that chose the house.
                if (step == 0)
                    step = 1;
                else if (step == 1)
                {
                    step = 2;
                    run.InTask(() => game.Call(Accept, flow, game.Call(LotCard, game.Get(Bin), lot)));
                }
                else if (step == 2 && game.Get(InTownStep, flow).ToString() == "ChosenState"
                    && !game.Is(Moving, controller))
                {
                    step = 3;
                    run.InTask(() => game.Call(Navigate, controller, "Play"));
                }
                return title + (step == 3 ? " is asked to play" : " is selected");
            });
        }

        // A family of the library buys the first empty house it can pay for,
        // unfurnished. The editor hands a new family over in the same way.
        internal static void MoveIn(LiveEvent run)
        {
            var game = run.Game;
            object controller = game.Get(Controller), map = game.Get(MapModel), flow = game.Get(LibraryFlow, controller);
            game.Call(OpenFlow, controller, flow);
            var families = LiveGame.Items(game.Get(Library, game.Get(Bin)))
                .Where(item => (ulong)game.Get(SavedLot, item) == ulong.MaxValue && (bool)game.Call(HasPeople, item)).ToList();
            object family = families.FirstOrDefault(item => run.Argument == null || string.Equals(run.Argument,
                Convert.ToString(game.Get(SavedName, item)).Replace(' ', '-'), StringComparison.OrdinalIgnoreCase));
            LiveEventSteps.Require(run, family != null, "the library has " + families.Count + " families, none of them fits");
            int funds = (int)game.Get(Funds, family);
            object house = GameLots(game).FirstOrDefault(lot => game.Is(IsHome, lot) && !game.Is(IsWorld, lot)
                && game.Get(Resident, lot) == null
                && !(bool)game.Call(IsEmpty, null, game.Get(LiveEventSteps.LotId, lot)) && (int)game.Call(Price, lot) <= funds);
            LiveEventSteps.Require(run, house != null, "no empty house costs " + funds + " or less");
            game.Call(AcceptSaved, flow, family);
            ulong id = (ulong)game.Get(LiveEventSteps.LotId, house);
            string title = "library household " + game.Get(SavedName, family) + " on lot " + id.ToString("X16");
            int step = 0;
            List<object> sold = null;
            run.FollowFrames(() =>
            {
                string now = LiveEventTable.StateName(game);
                object played = game.Get(Active);
                if (now == "LiveMode" && played != null && ReferenceEquals(game.Get(Resident, house), played))
                    return run.End(title + " is played, " + Left(run, sold));
                if (now != "PlayFlow")
                    return title + ": the game is in " + (now ?? "no state");
                if (step++ == 0)
                    run.InTask(() =>
                    {
                        sold = Furniture(game, id);
                        game.Call(BuyHouse, map, family, id, false);
                    });
                return title + " is asked to play";
            });
        }

        // What an unfurnished house is sold without.
        private static List<object> Furniture(LiveGame game, ulong lot)
        {
            var sim = game.Type("Actors.Sim");
            return game.Objects("Abstracts.GameObject", lot)
                .Where(item => !sim.IsInstanceOfType(item) && !(bool)game.Call(StaysInHouse, item)).ToList();
        }

        private static string Left(LiveEvent run, List<object> sold)
        {
            var left = sold.Where(item => !LiveEventSteps.IsDestroyed(run, item)).ToList();
            return (sold.Count - left.Count) + " of " + sold.Count + " pieces of furniture are gone"
                + string.Concat(left.Select(item => ", left " + run.Game.Name(item)).ToArray());
        }

        private static List<object> GameLots(LiveGame game)
        {
            return LiveGame.Items(game.Get(Lots));
        }

        private static ulong FindLot(LiveEvent run, object map)
        {
            var game = run.Game;
            var offered = new List<string>();
            var others = new SortedDictionary<string, int>(StringComparer.Ordinal);
            foreach (object lot in GameLots(game))
            {
                object family = game.Get(Resident, lot);
                ulong id = (ulong)game.Get(LiveEventSteps.LotId, lot);
                string validity = family == null ? "without a family" : game.Call(Validity, map, id).ToString();
                if (validity != "Valid")
                {
                    int count;
                    others.TryGetValue(validity, out count);
                    others[validity] = count + 1;
                    continue;
                }
                string name = Convert.ToString(game.Get(FamilyName, family)).Replace(' ', '-');
                if (run.Argument == null || string.Equals(name, run.Argument, StringComparison.OrdinalIgnoreCase)
                    || string.Equals(id.ToString("X16", CultureInfo.InvariantCulture), run.Argument,
                        StringComparison.OrdinalIgnoreCase))
                    return id;
                offered.Add(name + " " + id.ToString("X16"));
            }
            throw run.Refuse(offered.Count == 0 ? "the game offers no household; lots: "
                    + string.Join(", ", others.Select(pair => pair.Value + " " + pair.Key).ToArray())
                : "'" + run.Argument + "' is unknown; offered are " + string.Join(", ", offered.ToArray()));
        }
    }
}
