using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.Actors;
using Sims3.Gameplay.Core;

public static class LiveCameraTests
{
    private const BindingFlags Any =
        BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    private const long Hour = 120;
    private static readonly Type Watched = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveCamera", true);
    private static readonly List<string> Log = new List<string>();
    private static int known;

    // The argument is the folder with the extracted script DLLs of the game.
    public static int Main(string[] arguments)
    {
        if (arguments.Length == 1)
        {
            VerifyInstalledMembers(arguments[0]);
            return 0;
        }
        var view = Watched.GetField("View", Any);
        view.SetValue(null, Delegate.CreateDelegate(view.FieldType, typeof(LiveCameraTests).GetMethod("View", Any)));
        VerifyHourlyLine();
        VerifyPlayedSim();
        VerifyKey();
        VerifyNamedSims();
        VerifyLeavingSim();
        VerifyEventSims();
        VerifyFailures();
        Console.WriteLine("Live camera check passed.");
        return 0;
    }

    private static int View(float[] pose, out ulong followed)
    {
        for (int i = 0; i < 6; ++i)
            pose[i] = i + 0.25f;
        followed = Camera.Followed;
        return known;
    }

    private static void VerifyHourlyLine()
    {
        object camera = Start();
        known = 0;
        Observe(camera, 0);
        Require(Log.Count == 1 && Log[0] == "LIVE_CAMERA tick=0 eye=none target=none follows=none", "no camera yet");
        known = 1;
        Observe(camera, Hour - 1);
        Require(Log.Count == 1, "one line for one hour");
        Camera.Followed = 0x21;
        Observe(camera, Hour + 5);
        Require(Log.Count == 2 && Log[1] == "LIVE_CAMERA tick=125 eye=0.25,1.25,2.25 target=3.25,4.25,5.25 "
            + "follows=0000000000000021", "the pose and the followed object");
        Observe(camera, 2 * Hour);
        Require(Log.Count == 3 && Sims3.SimIFace.Simulator.Tasks.Count == 0, "nothing is asked of the game");
    }

    private static void VerifyPlayedSim()
    {
        object camera = Start();
        Follow(camera, 0, null);
        Require(Log.Count == 1 && Logged("the played Sim is requested"), "name the request");
        Rejects(() => Follow(camera, 0, null));
        Observe(camera, 0);
        Require(Logged("the played Sim is not in the world") && Sims3.SimIFace.Simulator.Tasks.Count == 0,
            "no call without a Sim");

        PlumbBob.SelectedActor = LotManager.Actors[0];
        Observe(camera, 1);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 0, "look again only after a game minute");
        Observe(camera, 2);
        Observe(camera, 4);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 1 && Camera.Calls == 0, "one call, from a script task");
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 1 && Camera.Followed == 0x21, "the game's own follow");
        Observe(camera, 6);
        Require(Logged("the camera follows Ada Lane 0x0000000000000021"), "confirm what the camera does");

        // Silent while nothing changes; a lost follow is asked for again.
        Log.Clear();
        Observe(camera, 8);
        Require(Log.Count == 0 && Sims3.SimIFace.Simulator.Tasks.Count == 0, "leave a running follow alone");
        Camera.Followed = 0;
        Observe(camera, 10);
        Sims3.SimIFace.Simulator.RunTasks();
        Observe(camera, 12);
        Require(Camera.Calls == 2 && Log.Count == 2 && Logged("Camera.LockToSim for Ada Lane"), "ask again");

        // On its way to another storey or house the Sim would walk out of sight.
        foreach (var move in new Action<Sim>[] { sim => sim.Level = 1, sim => sim.LotCurrent = new object() })
        {
            int calls = Camera.Calls;
            move(LotManager.Actors[0]);
            Observe(camera, 14);
            Sims3.SimIFace.Simulator.RunTasks();
            Require(Camera.Calls == calls + 1, "show the storey the Sim has gone to");
            Observe(camera, 16);
            Require(Sims3.SimIFace.Simulator.Tasks.Count == 0, "once for each move");
            camera.GetType().GetField("nextCheck", Any).SetValue(camera, 0L);
        }

        PlumbBob.SelectedActor = LotManager.Actors[1];
        Observe(camera, 14);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Followed == 0x22, "follow the new selection");
        PlumbBob.SelectedActor = null;
    }

    // The key that finds the played Sim: one call for each press, and the camera
    // is then free until the next one. The game clock may stand still.
    private static void VerifyKey()
    {
        object camera = Start();
        Show(camera);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 0, "no call without a Sim");
        PlumbBob.SelectedActor = LotManager.Actors[0];
        foreach (var other in new[] { Sims3.SimIFace.CameraControllerType.CAS, Sims3.SimIFace.CameraControllerType.Video })
        {
            Sims3.SimIFace.CameraController.Type = other;
            Show(camera);
            Sims3.SimIFace.Simulator.RunTasks();
            Sims3.SimIFace.CameraController.Type = Sims3.SimIFace.CameraControllerType.Main;
            Sims3.SimIFace.Simulator.RunTasks();
            Require(Camera.Calls == 0, "no call under another camera, nor after it");
        }
        Show(camera);
        Show(camera);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 1 && Camera.Calls == 0, "one call, from a script task");
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 1 && Camera.Followed == 0x21, "the game's own follow");
        Camera.Followed = 0;
        Observe(camera, 2);
        Observe(camera, 4);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 0, "the player may leave the Sim");
        Show(camera);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 2 && Camera.Followed == 0x21, "the key works again");
        LotManager.Actors[0].InWorld = false;
        Show(camera);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 2, "nothing for a Sim outside the world");
        LotManager.Actors[0].InWorld = true;

        // Beside a developer request for another Sim, which stays in force.
        camera = Start();
        Follow(camera, 0x22, null);
        Observe(camera, 0);
        Sims3.SimIFace.Simulator.RunTasks();
        Show(camera);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Followed == 0x21, "the played Sim for the key");
        Observe(camera, 2);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Followed == 0x22, "the requested Sim again");
        PlumbBob.SelectedActor = null;
    }

    private static void VerifyNamedSims()
    {
        foreach (var wanted in new[]
        {
            new { Id = 0x22UL, Name = (string)null }, new { Id = 0UL, Name = "кода лэйн" }, new { Id = 0UL, Name = "Кода" }
        })
        {
            object camera = Start();
            Follow(camera, wanted.Id, wanted.Name);
            Observe(camera, 0);
            Sims3.SimIFace.Simulator.RunTasks();
            Require(Camera.Followed == 0x22, "find the Sim " + wanted.Id + wanted.Name);
        }
        object unknown = Start();
        Follow(unknown, 0, "Nobody");
        Observe(unknown, 0);
        Observe(unknown, 2);
        Require(Log.FindAll(line => line.Contains("\"Nobody\" is not in the world")).Count == 1
            && Sims3.SimIFace.Simulator.Tasks.Count == 0, "say once that the Sim is missing");
    }

    // The game stops the follow of a Sim that leaves; the Sim may come back.
    private static void VerifyLeavingSim()
    {
        object camera = Start();
        Follow(camera, 0x22, null);
        Observe(camera, 0);
        Sims3.SimIFace.Simulator.RunTasks();
        Observe(camera, 2);
        Require(Logged("the camera follows Кода Лэйн 0x0000000000000022"), "the follow begins");
        Log.Clear();
        var sim = LotManager.Actors[1];
        LotManager.Actors.RemoveAt(1);
        Camera.Followed = 0;
        Observe(camera, 4);
        Observe(camera, 6);
        Require(Log.Count == 1 && Logged("0x0000000000000022 is not in the world")
            && Sims3.SimIFace.Simulator.Tasks.Count == 0, "one line and no call while the Sim is away");
        LotManager.Actors.Add(sim);
        Observe(camera, 8);
        Sims3.SimIFace.Simulator.RunTasks();
        Observe(camera, 10);
        Require(Camera.Calls == 2 && Logged("the camera follows Кода Лэйн"), "follow the Sim again");

        // It can also leave between the request and the script task.
        Camera.Followed = 0;
        Observe(camera, 12);
        LotManager.Actors.RemoveAt(1);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 2, "no call for a Sim that has left");
        LotManager.Actors.Add(sim);
    }

    // The camera goes from one Sim of the events to the next one, and back
    // to the played Sim when no event has any.
    private static void VerifyEventSims()
    {
        object camera = Start();
        ulong joined = 0;
        PlumbBob.SelectedActor = LotManager.Actors[0];
        Watched.GetMethod("FollowEvents", Any).Invoke(camera,
            new object[] { typeof(LiveCameraTests).Assembly, new Func<ulong>(() => joined) });
        long minute = 0;
        foreach (ulong id in new ulong[] { 0, 0x22, 0 })
        {
            joined = id;
            Observe(camera, minute += 2);
            Sims3.SimIFace.Simulator.RunTasks();
            Require(Camera.Followed == (id == 0 ? 0x21 : id), "follow the event's Sim " + id);
        }
        PlumbBob.SelectedActor = null;
    }

    private static void VerifyFailures()
    {
        // The game drops exceptions of a task, the log keeps them.
        object camera = Start();
        Follow(camera, 0x21, null);
        Camera.Refuse = true;
        Observe(camera, 0);
        Rejects(() => Sims3.SimIFace.Simulator.RunTasks());
        Require(Logged("the call failed: InvalidOperationException: no | camera"), "one line for one error");
        Camera.Refuse = false;

        // A stopped session leaves no call behind.
        camera = Start();
        Follow(camera, 0x21, null);
        Observe(camera, 0);
        Watched.GetMethod("Stop", Any).Invoke(camera, null);
        Sims3.SimIFace.Simulator.RunTasks();
        Require(Camera.Calls == 0, "no call after the end");

        // A game without these types loses the camera lines, not the session.
        camera = Start(typeof(object).Assembly);
        Follow(camera, 0x21, null);
        Observe(camera, 0);
        Observe(camera, Hour);
        Require(Log.Count == 2 && Log[1].StartsWith("LIVE_CAMERA_FAIL tick=0 TypeLoadException: "), "one line, then silence");
    }

    // Every member the switch finds by name, in the game's own assemblies.
    private static void VerifyInstalledMembers(string directory)
    {
        var load = new Func<string, Assembly>(name => Assembly.LoadFrom(Path.Combine(directory, name + ".dll")));
        load("ScriptCore");
        var simInterface = load("SimIFace");
        load("UI");
        load("Sims3GameplayObjects");
        var gameplay = load("Sims3GameplaySystems");
        var sim = gameplay.GetType("Sims3.Gameplay.Actors.Sim", true);
        var description = gameplay.GetType("Sims3.Gameplay.CAS.SimDescription", true);
        Require(gameplay.GetType("Sims3.Gameplay.Core.Camera", true).GetMethod("LockToSim", new[] { sim }) != null, "LockToSim");
        Require(sim.GetProperty("InWorld", Any).PropertyType == typeof(bool), "InWorld");
        Require(sim.GetProperty("LotCurrent", Any) != null && sim.GetProperty("Level", Any).PropertyType == typeof(int), "the storey");
        Require(gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true).GetProperty("SelectedActor", Any) != null
            && gameplay.GetType("Sims3.Gameplay.Core.LotManager", true).GetProperty("Actors", Any) != null, "the Sims");
        Require(sim.GetProperty("SimDescription", Any) != null && sim.GetProperty("ObjectId", Any) != null
            && description.GetProperty("FullName", Any) != null && description.GetProperty("FirstName", Any) != null, "the name");
        var controller = simInterface.GetType("Sims3.SimIFace.CameraController", true)
            .GetMethod("GetControllerType", Type.EmptyTypes).ReturnType;
        Require((int)Enum.Parse(controller, "Main") == 1, "the main camera");
        Require(simInterface.GetType("Sims3.SimIFace.ObjectGuid", true).GetField("mValue", Any) != null
            && simInterface.GetType("Sims3.SimIFace.Simulator", true).GetMethod("AddObject", new[] { typeof(object) }) != null
            && gameplay.GetType("Sims3.Gameplay.OneShotFunctionTask", true)
                .GetConstructor(new[] { gameplay.GetType("Sims3.Gameplay.Function", true) }) != null, "the task");
        Console.WriteLine("verified the members of the camera switch in the installed assemblies");
    }

    private static object Start(Assembly gameplay = null)
    {
        Log.Clear();
        Sims3.SimIFace.Simulator.Tasks.Clear();
        Camera.Followed = 0;
        Camera.Calls = 0;
        return Activator.CreateInstance(Watched, Any, null,
            new object[] { gameplay ?? typeof(LiveCameraTests).Assembly, Hour, new Action<string>(Log.Add) }, null);
    }

    private static void Follow(object camera, ulong id, string name)
    {
        Watched.GetMethod("Follow", Any).Invoke(camera, new object[] { typeof(LiveCameraTests).Assembly, id, name });
    }

    private static void Show(object camera)
    {
        Watched.GetMethod("ShowPlayed", Any).Invoke(camera, new object[] { typeof(LiveCameraTests).Assembly });
    }

    private static void Observe(object camera, long elapsed)
    {
        Watched.GetMethod("Observe", Any).Invoke(camera, new object[] { elapsed });
    }

    private static bool Logged(string text)
    {
        return Log.Exists(line => line.StartsWith("OPENHOOD_LIVE_FOLLOW: ") && line.Contains(text));
    }

    private static void Rejects(Action call)
    {
        try { call(); }
        catch (TargetInvocationException) { return; }
        throw new InvalidOperationException("Live camera check failed: expected a refusal");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException("Live camera check failed: " + message + "\n" + string.Join("\n", Log));
    }
}

namespace Sims3.SimIFace
{
    public struct ObjectGuid
    {
        public ulong mValue;
    }

    public enum CameraControllerType { Fly, Main, MainOld, Debug, CAS, Video }

    public static class CameraController
    {
        public static CameraControllerType Type = CameraControllerType.Main;
        public static CameraControllerType GetControllerType() { return Type; }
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
            var tasks = Tasks.ToArray();
            Tasks.Clear();
            foreach (Sims3.Gameplay.OneShotFunctionTask task in tasks)
                task.Function();
        }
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

namespace Sims3.Gameplay.Actors
{
    public sealed class Description
    {
        public string FirstName { get; set; }
        public string FullName { get; set; }
    }

    public sealed class Sim
    {
        public Sim(ulong id, string first, string last)
        {
            ObjectId = new SimIFace.ObjectGuid { mValue = id };
            SimDescription = new Description { FirstName = first, FullName = first + " " + last };
            InWorld = true;
        }

        public SimIFace.ObjectGuid ObjectId { get; private set; }
        public Description SimDescription { get; private set; }
        public object LotCurrent { get; set; }
        public int Level { get; set; }
        public bool InWorld { get; set; }
    }
}

namespace Sims3.Gameplay.Core
{
    public static class PlumbBob
    {
        public static Sim SelectedActor { get; set; }
    }

    public static class LotManager
    {
        private static readonly List<Sim> actors =
            new List<Sim> { new Sim(0x21, "Ada", "Lane"), new Sim(0x22, "Кода", "Лэйн") };
        public static IList<Sim> Actors { get { return actors; } }
    }

    public static class Camera
    {
        public static ulong Followed;
        public static int Calls;
        public static bool Refuse;

        public static void LockToSim(Sim actor)
        {
            if (Refuse)
                throw new InvalidOperationException("no\r\ncamera");
            ++Calls;
            Followed = actor.ObjectId.mValue;
        }

        public static void FollowSim(Sim actor) { throw new InvalidOperationException("It leaves the storey of the former view."); }
    }
}
