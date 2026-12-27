using System;
using System.Collections.Generic;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.UI;

public static class LiveSaveTests
{
    private const BindingFlags Hidden = BindingFlags.Instance | BindingFlags.NonPublic;
    private static readonly List<string> Log = new List<string>();
    private static ulong outcome;
    private static int notKept;

    public static int Main()
    {
        var live = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveSave", true);
        Hook(live, "Outcome", new Func<ulong>(() => outcome));
        Hook(live, "Slot", new Func<string>(() => @"C:\scratch\version-2\data.sims3"));
        Hook(live, "NotKept", new Func<int>(() => notKept));
        VerifySave();
        VerifyOpenedSlot();
        VerifyNewGame();
        VerifyDescription();
        VerifyFailures();
        VerifyObstacles();
        VerifyEnds();
        Console.WriteLine("Live save check passed.");
        return 0;
    }

    private static void VerifySave()
    {
        object save = Request(3);
        Observe(save, 299);
        Require(Options.Saves == 0 && Log.Count == 1, "nothing happens before the time");
        Observe(save, 300);
        Require(Options.Saves == 1 && !Options.Synchronous && Log.Count == 1, "the command runs in the game's own task");
        Require(Options.Name == "One.sims3", "the opened slot keeps its name, as after the load menu");
        Observe(save, 301);
        Require(Log.Count == 1, "a running save is only watched");
        notKept += 2;
        Finish(0);
        Observe(save, 302);
        Observe(save, 303);
        Require(Log.Count == 2 && Logged(@"saved to C:\scratch\version-2\data.sims3, result 0, took ")
            && Logged(" ms, 2 SAVED_TASK_NOT_KEPT"), "one line for the save");
        Require(Options.Saves == 1, "one request is one save");
        Stop(save);
        Require(Log.Count == 2, "a finished request ends silently");

        save = Request(3);
        Options.Name = "Mine.sims3";
        Observe(save, 300);
        Require(Options.Name == "Mine.sims3", "a name of the player stays");
    }

    // Every interactive session does this before the player can reach the menu.
    private static void VerifyOpenedSlot()
    {
        var fixture = typeof(LiveSaveTests).Assembly;
        var name = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveSave", true)
            .GetMethod("NameOpenedSlot", BindingFlags.Static | BindingFlags.NonPublic);
        Func<bool> run = () => (bool)name.Invoke(null, new object[] { fixture, fixture });
        Options.Reset();
        Require(run() && Options.Name == "One.sims3" && Options.Saves == 0, "the opened slot has its name before a save");
        Options.Name = "Mine.sims3";
        Require(run() && Options.Name == "Mine.sims3", "a name that the game has set stays");
        Environment.SetEnvironmentVariable("OPENHOOD_BOOT_SLOT", "Player.sims3");
        try
        {
            Options.Reset();
            Require(run() && Options.Name == "Player.sims3", "a slot of the main menu keeps the name of the player");
        }
        finally { Environment.SetEnvironmentVariable("OPENHOOD_BOOT_SLOT", null); }
        Sims3.SimIFace.LoadSaveFileInfo.Slot = null;
        try
        {
            Options.Reset();
            Require(!run() && Options.Name == null, "a new game asks the player for a name");
        }
        finally { Sims3.SimIFace.LoadSaveFileInfo.Slot = @"D:\Saves\One.sims3"; }
    }

    // A new game has no slot. It takes the name that the dialog of the game would offer.
    private static void VerifyNewGame()
    {
        Sims3.SimIFace.LoadSaveFileInfo.Slot = null;
        try
        {
            Sims3.Gameplay.GameStates.WorldFileMetadata = new Sims3.Gameplay.Town { mCaption = "Quiet Bay.world" };
            object save = Request(1);
            Observe(save, 100);
            Require(Options.Name == "Quiet Bay.sims3" && Options.Saves == 1, "the name of the town");

            save = Request(1);
            Options.Existing = "Quiet Bay";
            Observe(save, 100);
            Require(Options.Saves == 0 && Logged("a save with the name of the town exists"), "no slot is replaced unasked");
        }
        finally { Sims3.SimIFace.LoadSaveFileInfo.Slot = @"D:\Saves\One.sims3"; }
    }

    private static void VerifyDescription()
    {
        Sims3.Gameplay.CAS.Household.ActiveHousehold = Sims3.Gameplay.CAS.Household.sHouseholdList[0];
        try
        {
            object save = Request(1);
            Observe(save, 0);
            Observe(save, 100);
            const string town = " tick 77, 2 lots, 1 households, 2 Sims, 1 of them in the world, 1 relationships, "
                + "funds 500, household 0000000000000009, interactions System.Object absent";
            Require(Log.Count == 3 && Logged("the session starts with" + town) && Logged("the save starts with" + town),
                "both moments are described alike");
        }
        finally { Sims3.Gameplay.CAS.Household.ActiveHousehold = null; }
    }

    private static void VerifyFailures()
    {
        object save = Request(1);
        Observe(save, 100);
        Finish(12);
        Observe(save, 101);
        Require(Log.Count == 2 && Logged("the save failed with result 12") && Logged(", 0 SAVED_TASK_NOT_KEPT"),
            "name the result");

        save = Request(1);
        Observe(save, 100);
        Options.Running = false;
        Observe(save, 101);
        Require(Log.Count == 2 && Logged("nothing was written"), "a declined command is no success");

        save = Request(1);
        Options.Refuse = true;
        Observe(save, 100);
        Observe(save, 101);
        Require(Log.Count == 2 && Logged("no longer followed: System.InvalidOperationException: no | save"),
            "one line for one error");
    }

    private static void VerifyObstacles()
    {
        var obstacles = new Dictionary<string, Action<bool>>
        {
            { "another save is running", on => Options.Running = on },
            { "not in a state that can be saved", on => Options.Savable = !on },
            { "locked saves (Ui/Locked)", on => Sims3.Gameplay.Gameflow.Locked = on },
            { "a modal window is open", on => Sims3.UI.UIManager.Modal = on },
            { "a screen capture is running", on => Sims3.UI.ScreenGrabController.InProgress = on },
            { "the interface has locked saves", on => Options.Current.Lock(on) },
            { "the clipboard of Edit Town is not empty", on => EditTownModel.Lots = on ? 1 : 0 },
            { "an emergency at home (Death)", on => HudModel.Emergency = on }
        };
        foreach (var obstacle in obstacles)
        {
            object save = Request(1);
            obstacle.Value(true);
            Observe(save, 100);
            Observe(save, 101);
            Require(Options.Saves == 0 && Log.Count == 2 && Logged("the save waits: ") && Logged(obstacle.Key), obstacle.Key);
            obstacle.Value(false);
            Observe(save, 102);
            Require(Options.Saves == 1 && Log.Count == 2, "save after: " + obstacle.Key);
        }
    }

    private static void VerifyEnds()
    {
        object save = Request(1);
        Observe(save, 99);
        Stop(save);
        Stop(save);
        Require(Log.Count == 2 && Logged("not saved: the session ended first"), "an early end is named once");
        save = Request(1);
        Observe(save, 100);
        Stop(save);
        Require(Logged("the session ended during the save"), "an end inside the save is named");
    }

    private static void Finish(uint code)
    {
        outcome = ((outcome >> 32) + 1) << 32 | code;
        Options.Running = false;
    }

    private static object Request(int minutes)
    {
        Log.Clear();
        Options.Reset();
        var fixture = typeof(LiveSaveTests).Assembly;
        return Activator.CreateInstance(typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveSave", true),
            Hidden, null, new object[] { fixture, fixture, minutes, 100L, new Action<string>(Log.Add) }, null);
    }

    private static void Hook(Type live, string name, Delegate value)
    {
        live.GetField(name, BindingFlags.Static | BindingFlags.NonPublic).SetValue(null, value);
    }

    private static void Observe(object save, long elapsed)
    {
        save.GetType().GetMethod("Observe", Hidden).Invoke(save, new object[] { elapsed });
    }

    private static void Stop(object save)
    {
        save.GetType().GetMethod("Stop", Hidden).Invoke(save, null);
    }

    private static bool Logged(string text)
    {
        return Log.Exists(line => line.StartsWith("OPENHOOD_LIVE_SAVE: ") && line.Contains(text));
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException("Live save check failed: " + message + "\n" + string.Join("\n", Log));
    }
}

namespace Sims3.SimIFace
{
    public sealed class LoadSaveFileInfo : IDisposable
    {
        public static string Slot = @"D:\Saves\One.sims3";
        public string ID { get { return Slot; } }
        public void Dispose() { }
    }

    public sealed class LoadSaveManager
    {
        public static LoadSaveFileInfo GetCurrentSaveGameInfo() { return new LoadSaveFileInfo(); }
    }
}

namespace Sims3.Gameplay.CAS
{
    public sealed class SimDescription
    {
        public Sim CreatedSim { get; set; }
    }

    public sealed class Sim
    {
        public object CurrentInteraction { get { return new object(); } }
    }

    public sealed class Household
    {
        public static List<Household> sHouseholdList = new List<Household> { new Household() };
        public static Household ActiveHousehold { get; set; }
        public ulong HouseholdId { get { return 9; } }
        public int FamilyFunds { get { return 500; } }
        public List<SimDescription> AllSimDescriptions
        {
            get { return new List<SimDescription> { new SimDescription { CreatedSim = new Sim() }, new SimDescription() }; }
        }
    }
}

namespace Sims3.Gameplay.Core
{
    public static class LotManager
    {
        private static Dictionary<ulong, object> sLots = new Dictionary<ulong, object> { { 1, null }, { 2, null } };
        private static List<object> sActorList = new List<object> { null };
        internal static int Count { get { return sLots.Count + sActorList.Count; } }
    }
}

namespace Sims3.Gameplay.Socializing
{
    public static class Relationship
    {
        public static Dictionary<int, Dictionary<int, int>> sAllRelationships =
            new Dictionary<int, Dictionary<int, int>> { { 1, new Dictionary<int, int> { { 2, 3 } } } };
    }
}

namespace Sims3.Gameplay.Utilities
{
    public static class SimClock
    {
        public static long CurrentTicks { get { return 77; } }
    }
}

namespace Sims3.UI
{
    public interface IOptionsModel { }

    public sealed class UIManager
    {
        public static bool Modal;
        public static object GetModalWindow() { return Modal ? new object() : null; }
    }

    public class ScreenGrabController
    {
        public static bool InProgress { get; set; }
    }
}

namespace Sims3.Gameplay
{
    public sealed class Town
    {
        public string mCaption;
    }

    public static class GameStates
    {
        internal static Town WorldFileMetadata { get; set; }
    }

    public class GameflowBase
    {
        public static GameflowBase Singleton { get { return null; } }
        public virtual bool IsSaveDisabled(out string key) { key = null; return true; }
    }

    public sealed class Gameflow : GameflowBase
    {
        public static bool Locked;
        private static readonly Gameflow single = new Gameflow();
        public new static Gameflow Singleton { get { return single; } }
        public override bool IsSaveDisabled(out string key)
        {
            key = Locked ? "Ui/Locked" : null;
            return Locked;
        }
    }
}

namespace Sims3.Gameplay.UI
{
    public sealed class HudModel
    {
        public static bool Emergency;
        public bool CheckForEmergency(ref string warning)
        {
            if (Emergency)
                warning = "Death";
            return Emergency;
        }
    }

    public sealed class Options : Sims3.UI.IOptionsModel
    {
        public static int Saves;
        public static bool Synchronous, Running, Savable, Refuse;
        public static string Name;

        public static void Reset()
        {
            Saves = 0;
            Synchronous = Running = Refuse = false;
            Savable = true;
            Name = Existing = null;
        }

        public static string Existing;
        private static bool SaveFileNameExists(string name) { return name == Existing; }

        public static Options Current;
        private bool mUIDisableSave;
        public Options() { Current = this; }
        public void Lock(bool on) { mUIDisableSave = on; }
        public bool Locked { get { return mUIDisableSave; } }

        public string SaveName { get { return Name; } set { Name = value; } }
        public bool SaveGameInProgress { get { return Running; } }
        public bool CanSaveGame() { return Savable; }
        public bool SaveGame(bool synchronous)
        {
            if (Refuse)
                throw new InvalidOperationException("no\nsave");
            ++Saves;
            Synchronous = synchronous;
            return Running = true;
        }

        public bool SaveGame(bool synchronous, bool useName) { return false; }
    }

    public sealed class EditTownModel
    {
        public static int Lots;
        public List<string> GetGameBinInfoList() { return new List<string>(new string[Lots]); }
    }

    public class Responder
    {
        private readonly EditTownModel town = new EditTownModel();
        public EditTownModel EditTownModel { get { return town; } }
        private static readonly Responder instance = new Responder();
        private readonly Options options = new Options();
        private readonly HudModel hud = new HudModel();
        public static Responder Instance { get { return instance; } }
        public Sims3.UI.IOptionsModel OptionsModel { get { return options; } }
        public HudModel HudModel { get { return hud; } }
    }
}
