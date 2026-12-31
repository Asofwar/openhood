using System;
using System.Collections;
using System.Globalization;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;

namespace OpenHood.Compat
{
    // Where the scripts' camera looks, one line for each game hour of a live
    // session. The key of the window that finds the played Sim calls the game's
    // own Camera.LockToSim, and a developer request also keeps the camera on one Sim.
    internal sealed class LiveCamera
    {
        private const string Prefix = "OPENHOOD_LIVE_FOLLOW: ";
        private const BindingFlags Instance =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
        private const BindingFlags Static =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        // Fills the eye and the target. The answer is 0 without a camera.
        internal delegate int Reading(float[] pose, out ulong followed);
        internal static Reading View = NativeView;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_script_camera_v1", ExactSpelling = true)]
        private static extern int NativeView([Out, MarshalAs(UnmanagedType.LPArray, SizeConst = 6)] float[] pose,
            out ulong followed);

        private static LiveCamera current;

        private readonly Assembly gameplay;
        private readonly long hourTicks;
        private readonly long minuteTicks;
        private readonly Action<string> log;
        private Assembly simInterface;
        private ulong wanted;
        private string name;
        private bool following;
        // The player asked for the played Sim, whoever else is requested.
        private bool toPlayed;
        // The Sim of the requested events that the camera shows, or 0.
        private Func<ulong> participant;
        private long nextLine;
        private long nextCheck;
        private string said;
        private bool stopped;
        // Where the followed Sim was when the game last chose the storey for it.
        private object shownLot;
        private int shownLevel;

        internal LiveCamera(Assembly gameplay, long hourTicks, Action<string> log)
        {
            if (hourTicks < 60)
                throw new ArgumentOutOfRangeException("hourTicks");
            this.gameplay = gameplay;
            this.hourTicks = hourTicks;
            minuteTicks = hourTicks / 60;
            this.log = log;
        }

        // By ID or by name, or the Sim the player has selected without both.
        internal void Follow(Assembly simInterface, ulong id, string name)
        {
            if (following)
                throw new InvalidOperationException("A Sim to follow is already requested.");
            this.simInterface = simInterface;
            wanted = id;
            this.name = name;
            following = true;
            Say(Wanted() + " is requested with the next frame");
        }

        // The Sim that the requested events are about, or the played Sim.
        internal void FollowEvents(Assembly simInterface, Func<ulong> participant)
        {
            this.participant = participant;
            Follow(simInterface, 0, null);
        }

        // One call for each press. It runs in the next pass of the scheduler, paused or not.
        internal void ShowPlayed(Assembly simInterface)
        {
            this.simInterface = simInterface;
            toPlayed = true;
            StartScriptTask();
        }

        // Called between frames on the driver thread.
        internal void Observe(long elapsed)
        {
            if (stopped)
                return;
            try
            {
                if (following && elapsed >= nextCheck)
                {
                    // Scripts and lost targets end a follow, so look again each minute.
                    nextCheck = checked((elapsed / minuteTicks + 1) * minuteTicks);
                    Keep();
                }
                if (elapsed >= nextLine)
                {
                    nextLine = checked((elapsed / hourTicks + 1) * hourTicks);
                    log(Describe(elapsed));
                }
            }
            catch (Exception error)
            {
                stopped = true;
                log("LIVE_CAMERA_FAIL tick=" + elapsed.ToString(CultureInfo.InvariantCulture) + " " + Line(error));
            }
        }

        internal void Stop()
        {
            if (ReferenceEquals(current, this))
                current = null;
        }

        private void Keep()
        {
            object sim = Find();
            if (sim == null)
            {
                Say(Wanted() + " is not in the world");
                return;
            }
            ulong followed;
            View(new float[6], out followed);
            // The game shows the storey of the Sim when the follow begins, like
            // a click on the portrait. After that it stays, wherever the Sim goes.
            if (followed == Id(sim) && ReferenceEquals(shownLot, Get(sim, "LotCurrent"))
                && shownLevel == (int)Get(sim, "Level"))
                Say("the camera follows " + About(sim));
            else
                StartScriptTask();
        }

        // The camera tells the followed Sim's scripts, which expect a task.
        private void StartScriptTask()
        {
            if (ReferenceEquals(current, this))
                return;
            var function = gameplay.GetType("Sims3.Gameplay.Function", true);
            var task = gameplay.GetType("Sims3.Gameplay.OneShotFunctionTask", true)
                .GetConstructor(new[] { function });
            var add = simInterface.GetType("Sims3.SimIFace.Simulator", true)
                .GetMethod("AddObject", new[] { typeof(object) });
            if (task == null || add == null)
                throw new MissingMethodException("Sims3.Gameplay.OneShotFunctionTask or Simulator.AddObject");
            var entry = Delegate.CreateDelegate(function, typeof(LiveCamera).GetMethod("RunTask", Static));
            current = this;
            add.Invoke(null, new[] { task.Invoke(new object[] { entry }) });
        }

        private static void RunTask()
        {
            var request = current;
            current = null;
            if (request == null)
                return;
            try
            {
                request.Ask();
            }
            catch (Exception error)
            {
                // The game's task drops every exception without a word.
                request.Say("the call failed: " + Line(error));
                throw;
            }
        }

        private void Ask()
        {
            bool pressed = toPlayed;
            toPlayed = false;
            // Create-a-Sim and the photo mode have cameras of their own. The move
            // would start from their view and run after them.
            if (pressed && !MainCamera())
                return;
            // The Sim can leave between the request and the task.
            object sim = pressed ? Played() : Find();
            // A click on a portrait leaves a Sim outside the world alone as well.
            if (sim == null || pressed && !(bool)Get(sim, "InWorld"))
                return;
            var follow = gameplay.GetType("Sims3.Gameplay.Core.Camera", true)
                .GetMethod("LockToSim", new[] { sim.GetType() });
            if (follow == null)
                throw new MissingMethodException("Sims3.Gameplay.Core.Camera", "LockToSim");
            if (pressed)
                log("The camera goes to the played Sim: Camera.LockToSim for " + About(sim));
            else
                Say("Camera.LockToSim for " + About(sim));
            follow.Invoke(null, new[] { sim });
            if (pressed)
                return;
            shownLot = Get(sim, "LotCurrent");
            shownLevel = (int)Get(sim, "Level");
        }

        private object Find()
        {
            ulong joined = participant == null ? wanted : participant();
            if (joined == 0 && name == null)
                return Played();
            var actors = (IEnumerable)gameplay.GetType("Sims3.Gameplay.Core.LotManager", true)
                .GetProperty("Actors", Static).GetValue(null, null);
            foreach (object sim in actors)
                if (sim != null && (name == null ? Id(sim) == joined : Named(sim)))
                    return sim;
            return null;
        }

        private bool MainCamera()
        {
            return simInterface.GetType("Sims3.SimIFace.CameraController", true)
                .GetMethod("GetControllerType", Type.EmptyTypes).Invoke(null, null).ToString() == "Main";
        }

        private object Played()
        {
            return gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true)
                .GetProperty("SelectedActor", Static).GetValue(null, null);
        }

        // A full name or a first name.
        private bool Named(object sim)
        {
            object description = Get(sim, "SimDescription");
            if (description == null)
                return false;
            foreach (string part in new[] { "FullName", "FirstName" })
                if (name.Equals((string)Get(description, part), StringComparison.OrdinalIgnoreCase))
                    return true;
            return false;
        }

        private string Wanted()
        {
            return participant != null ? "the Sim of the events" : name != null ? "\"" + name + "\"" : wanted != 0 ? "0x" + Hex(wanted) : "the played Sim";
        }

        private static string About(object sim)
        {
            object description = Get(sim, "SimDescription");
            return (description == null ? "a removed Sim" : Get(description, "FullName")) + " 0x" + Hex(Id(sim));
        }

        private static ulong Id(object sim)
        {
            object id = Get(sim, "ObjectId");
            return (ulong)id.GetType().GetField("mValue", Instance).GetValue(id);
        }

        private static object Get(object target, string property)
        {
            var found = target.GetType().GetProperty(property, Instance);
            if (found == null)
                throw new MissingMemberException(target.GetType().FullName, property);
            return found.GetValue(target, null);
        }

        private static string Describe(long elapsed)
        {
            var pose = new float[6];
            ulong followed;
            bool known = View(pose, out followed) == 1;
            return new StringBuilder("LIVE_CAMERA tick=").Append(elapsed.ToString(CultureInfo.InvariantCulture))
                .Append(" eye=").Append(known ? Point(pose, 0) : "none")
                .Append(" target=").Append(known ? Point(pose, 3) : "none")
                .Append(" follows=").Append(followed == 0 ? "none" : Hex(followed)).ToString();
        }

        private static string Point(float[] pose, int at)
        {
            return string.Join(",", Array.ConvertAll(new[] { pose[at], pose[at + 1], pose[at + 2] },
                value => value.ToString("0.##", CultureInfo.InvariantCulture)));
        }

        private static string Hex(ulong value)
        {
            return value.ToString("X16", CultureInfo.InvariantCulture);
        }

        private static string Line(Exception error)
        {
            Exception cause = error.GetBaseException();
            return cause.GetType().Name + ": " + cause.Message.Replace("\r", "").Replace("\n", " | ");
        }

        // Changes only: the same answer comes back every minute.
        private void Say(string text)
        {
            if (text != said)
                log(Prefix + text);
            said = text;
        }
    }
}
