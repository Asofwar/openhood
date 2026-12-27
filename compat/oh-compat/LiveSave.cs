using System;
using System.Collections;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // A developer request for one save in a live session. It runs the game's own
    // Save command and reports what came of it. The command asks a player about a
    // modal window, an emergency or a locked save. Nobody answers here, so the
    // request reads the same conditions first and waits until none of them holds.
    internal sealed class LiveSave
    {
        private const string Prefix = "OPENHOOD_LIVE_SAVE: ";
        private const long SlowMilliseconds = 60000;
        private const BindingFlags Static =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.DeclaredOnly;

        // Finished saves in the upper half, the last result in the lower half.
        internal static Func<ulong> Outcome = NativeOutcome;
        internal static Func<string> Slot = NativeSlot;
        internal static Func<int> NotKept = () => TaskControlBridge.NotKept;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_outcome_v1", ExactSpelling = true)]
        private static extern ulong NativeOutcome();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_slot_path_v1", ExactSpelling = true)]
        private static extern uint NativeSlotPath([Out] char[] buffer, uint capacity);

        private readonly Assembly gameplay;
        private readonly Assembly simInterface;
        private readonly long dueTicks;
        private readonly Action<string> log;
        private object options;
        private Stopwatch clock;
        private ulong before;
        private int notKept;
        private bool described;
        private bool waiting;
        private bool slow;
        private bool done;

        internal LiveSave(Assembly gameplay, Assembly simInterface, int minutes, long minuteTicks, Action<string> log)
        {
            if (minutes < 1 || minuteTicks < 1)
                throw new ArgumentOutOfRangeException("minutes");
            this.gameplay = gameplay;
            this.simInterface = simInterface;
            this.log = log;
            dueTicks = checked(minutes * minuteTicks);
            Report("a save is due after " + minutes + " game minutes");
        }

        // Called between frames on the driver thread.
        internal void Observe(long elapsed)
        {
            if (!described)
                described = Describe("the session starts with");
            if (done || elapsed < dueTicks)
                return;
            try
            {
                if (clock == null)
                    Start();
                else
                    Watch();
            }
            catch (Exception error)
            {
                done = true;
                Report("the save is no longer followed: " + Unwrap(error));
            }
        }

        // A session can end before the save, which must not pass for a success.
        internal void Stop()
        {
            if (!done)
                Report(clock == null ? "not saved: the session ended first" : "the session ended during the save");
            done = true;
        }

        private void Start()
        {
            object responder = Type("Sims3.Gameplay.UI.Responder").GetProperty("Instance", Static).GetValue(null, null);
            options = Get(responder, "OptionsModel");
            string obstacle = Obstacle(responder);
            if (obstacle != null)
            {
                if (!waiting)
                    Report("the save waits: " + obstacle);
                waiting = true;
                return;
            }
            if (string.IsNullOrEmpty((string)Get(options, "SaveName")) && !NameOpenedSlot(gameplay, simInterface))
                NameNewGame();
            Describe("the save starts with");
            before = Outcome();
            notKept = NotKept();
            clock = Stopwatch.StartNew();
            // The command itself, in the script task that the game makes for it.
            Method(options.GetType(), "SaveGame", typeof(bool)).Invoke(options, new object[] { false });
        }

        // The game's load menu keeps the name of the slot it opens, and its Save
        // command asks for a name only when there is none. This host opens the
        // slot without that menu. Without a name the command deletes the slot that
        // the player types and agrees to replace, and then writes the opened one.
        internal static bool NameOpenedSlot(Assembly gameplay, Assembly simInterface)
        {
            using (var info = (IDisposable)Method(simInterface.GetType("Sims3.SimIFace.LoadSaveManager", true),
                "GetCurrentSaveGameInfo").Invoke(null, null))
            {
                string id = info == null ? null : (string)Get(info, "ID");
                if (string.IsNullOrEmpty(id))
                    return false;
                object responder = gameplay.GetType("Sims3.Gameplay.UI.Responder", true)
                    .GetProperty("Instance", Static).GetValue(null, null);
                object options = Get(responder, "OptionsModel");
                if (string.IsNullOrEmpty((string)Get(options, "SaveName")))
                    options.GetType().GetProperty("SaveName").SetValue(options, SlotName(id), null);
                return true;
            }
        }

        // The main menu opens a slot of the store by its revision, whose folder
        // does not carry the name that the player gave.
        private static string SlotName(string id)
        {
            string name = Environment.GetEnvironmentVariable("OPENHOOD_BOOT_SLOT");
            return string.IsNullOrEmpty(name) ? Path.GetFileName(id) : name;
        }

        // A new game has no slot, and nobody answers here: it takes the name that
        // the game would offer, unless a save has it.
        private void NameNewGame()
        {
            string name = TownName();
            if (name != null)
                options.GetType().GetProperty("SaveName").SetValue(options, name, null);
        }

        private string TownName()
        {
            object world = Type("Sims3.Gameplay.GameStates").GetProperty("WorldFileMetadata", Static | BindingFlags.NonPublic).GetValue(null, null);
            var caption = world == null ? null : world.GetType().GetField("mCaption");
            string name = caption == null ? null : (string)caption.GetValue(world);
            if (string.IsNullOrEmpty(name))
                return null;
            if (name.EndsWith(".world", StringComparison.OrdinalIgnoreCase))
                name = name.Substring(0, name.Length - 6);
            var exists = options.GetType().GetMethod("SaveFileNameExists",
                BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(string) }, null);
            if (exists == null)
                throw new MissingMethodException(options.GetType().FullName, "SaveFileNameExists");
            if ((bool)exists.Invoke(null, new object[] { name }))
                throw new InvalidOperationException("a save with the name of the town exists");
            return name + ".sims3";
        }

        private string Obstacle(object responder)
        {
            if ((bool)Get(options, "SaveGameInProgress"))
                return "another save is running";
            if (!(bool)Method(options.GetType(), "CanSaveGame").Invoke(options, null))
                return "the game is not in a state that can be saved";
            object gameflow = Type("Sims3.Gameplay.Gameflow").GetProperty("Singleton", Static).GetValue(null, null);
            var reason = new object[1];
            if ((bool)Method(gameflow.GetType(), "IsSaveDisabled", typeof(string).MakeByRefType()).Invoke(gameflow, reason))
                return "the game has locked saves (" + reason[0] + ")";
            var ui = Type("Sims3.Gameplay.UI.Responder").GetProperty("OptionsModel").PropertyType.Assembly;
            if (Method(ui.GetType("Sims3.UI.UIManager", true), "GetModalWindow").Invoke(null, null) != null)
                return "a modal window is open";
            if ((bool)ui.GetType("Sims3.UI.ScreenGrabController", true).GetProperty("InProgress", Static).GetValue(null, null))
                return "a screen capture is running";
            var locked = options.GetType().GetField("mUIDisableSave", BindingFlags.Instance | BindingFlags.NonPublic);
            if (locked == null)
                throw new MissingFieldException(options.GetType().FullName, "mUIDisableSave");
            if ((bool)locked.GetValue(options))
                return "the interface has locked saves";
            object town = Get(responder, "EditTownModel");
            if (town != null && ((ICollection)Method(town.GetType(), "GetGameBinInfoList").Invoke(town, null)).Count != 0)
                return "the clipboard of Edit Town is not empty";
            object hud = Get(responder, "HudModel");
            if ((bool)Method(hud.GetType(), "CheckForEmergency", typeof(string).MakeByRefType()).Invoke(hud, reason))
                return "an emergency at home (" + reason[0] + ")";
            return null;
        }

        // What the scripts of the game see. The line of a save and the first one of
        // the session that loads it must agree. False until a household is played.
        private bool Describe(string moment)
        {
            const BindingFlags any = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            try
            {
                Type households = Type("Sims3.Gameplay.CAS.Household");
                object active = households.GetProperty("ActiveHousehold", any).GetValue(null, null);
                if (active == null)
                    return false;
                Type lots = Type("Sims3.Gameplay.Core.LotManager");
                var all = (ICollection)households.GetField("sHouseholdList", any).GetValue(null);
                int sims = 0, relationships = 0;
                foreach (object household in all)
                    sims += ((ICollection)Get(household, "AllSimDescriptions")).Count;
                var known = (IDictionary)Type("Sims3.Gameplay.Socializing.Relationship").GetField("sAllRelationships", any).GetValue(null);
                foreach (ICollection of in known.Values)
                    relationships += of.Count;
                string running = "";
                foreach (object member in (IEnumerable)Get(active, "AllSimDescriptions"))
                {
                    object sim = Get(member, "CreatedSim");
                    object interaction = sim == null ? null : Get(sim, "CurrentInteraction");
                    running += " " + (sim == null ? "absent" : interaction == null ? "idle" : interaction.GetType().FullName);
                }
                Report(moment + " tick " + Type("Sims3.Gameplay.Utilities.SimClock").GetProperty("CurrentTicks", any).GetValue(null, null)
                    + ", " + ((ICollection)lots.GetField("sLots", any).GetValue(null)).Count + " lots, " + all.Count + " households, "
                    + sims + " Sims, " + ((ICollection)lots.GetField("sActorList", any).GetValue(null)).Count + " of them in the world, "
                    + relationships + " relationships, funds " + Get(active, "FamilyFunds") + ", household "
                    + ((ulong)Get(active, "HouseholdId")).ToString("X16") + ", interactions" + running);
            }
            catch (Exception error)
            {
                Report("the town is not described: " + Unwrap(error).Message);
            }
            return true;
        }

        private void Watch()
        {
            if ((bool)Get(options, "SaveGameInProgress"))
            {
                if (slow || clock.ElapsedMilliseconds < SlowMilliseconds)
                    return;
                slow = true;
                Report("the save has not finished after " + clock.ElapsedMilliseconds + " ms, "
                    + Result() + "; the game may wait for an answer to its dialog");
                return;
            }
            done = true;
            Report(Result() + ", took " + clock.ElapsedMilliseconds + " ms, "
                + (NotKept() - notKept) + " SAVED_TASK_NOT_KEPT");
        }

        private string Result()
        {
            ulong now = Outcome();
            if (now >> 32 == before >> 32)
                return "nothing was written: the game did not ask for the file";
            uint code = (uint)now;
            return code == 0 ? "saved to " + (Slot() ?? "an unknown slot") + ", result 0"
                : "the save failed with result " + code + ", see the line SaveGame failed";
        }

        private static string NativeSlot()
        {
            var buffer = new char[32768];
            int length = (int)NativeSlotPath(buffer, (uint)buffer.Length);
            return length == 0 ? null : new string(buffer, 0, length);
        }

        private Type Type(string name)
        {
            return gameplay.GetType(name, true);
        }

        private static object Get(object target, string name)
        {
            var property = target.GetType().GetProperty(name);
            if (property == null)
                throw new MissingMemberException(target.GetType().FullName, name);
            return property.GetValue(target, null);
        }

        private static MethodInfo Method(Type type, string name, params Type[] arguments)
        {
            var method = type.GetMethod(name, arguments);
            if (method == null)
                throw new MissingMethodException(type.FullName, name);
            return method;
        }

        private static Exception Unwrap(Exception error)
        {
            var call = error as TargetInvocationException;
            return call == null || call.InnerException == null ? error : call.InnerException;
        }

        // One event is one line of the stage log.
        private void Report(string text)
        {
            log(Prefix + text.Replace("\r", "").Replace("\n", " | "));
        }
    }
}
