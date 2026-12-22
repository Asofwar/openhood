using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;

namespace OpenHood.Compat
{
    // A developer request for one death in a live session. It calls the game's
    // own entry points once and reports what the game answered. Every rule
    // about who may die stays in the game; Refusal only reads its conditions
    // again, in its order, to name the one that failed.
    internal sealed class LiveDeath
    {
        private const string Prefix = "OPENHOOD_LIVE_METEOR: ";
        private const int SceneLimit = 400;
        private const BindingFlags Instance =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
        private const BindingFlags Static =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        private static LiveDeath current;

        private readonly Assembly gameplay;
        private readonly Assembly simInterface;
        private readonly Assembly scriptCore;
        private readonly object household;
        private readonly Action<string> log;
        private readonly long dueTicks;
        private readonly long minuteTicks;
        private readonly bool direct;
        private readonly Dictionary<object, string> states = new Dictionary<object, string>();
        private readonly Dictionary<object, string> reapers = new Dictionary<object, string>();
        private FieldInfo errorField;
        private Delegate errorListener;
        private long nextCount;
        private readonly Dictionary<object, string> scenes = new Dictionary<object, string>();
        private int sceneLines;
        private HashSet<string> graves;
        private bool started;
        private bool watching = true;

        internal LiveDeath(Assembly gameplay, Assembly simInterface, Assembly scriptCore, object household,
            int minutes, bool direct, long minuteTicks, Action<string> log)
        {
            if (minutes < 1 || minuteTicks < 1)
                throw new ArgumentOutOfRangeException("minutes");
            this.gameplay = gameplay;
            this.simInterface = simInterface;
            this.scriptCore = scriptCore;
            this.household = household;
            this.direct = direct;
            this.minuteTicks = minuteTicks;
            this.log = log;
            dueTicks = checked(minutes * minuteTicks);
            Report((direct ? "Sim.Kill(Meteor)" : "Meteor.TriggerMeteorEvent") + " is due after "
                + minutes + " game minutes");
            ListenForScriptErrors();
        }

        // Called between frames on the driver thread.
        internal void Observe(long elapsed)
        {
            if (!started && elapsed >= dueTicks)
            {
                started = true;
                StartScriptTask();
            }
            if (!started || !watching)
                return;
            try
            {
                Watch(elapsed);
            }
            catch (Exception error)
            {
                watching = false;
                Report("the household is no longer watched: " + Unwrap(error));
            }
        }

        internal void Stop()
        {
            if (errorListener != null)
                errorField.SetValue(null, Delegate.Remove((Delegate)errorField.GetValue(null), errorListener));
            errorListener = null;
            if (ReferenceEquals(current, this))
                current = null;
        }

        // The game's calls may yield, so they need a script task of the game.
        private void StartScriptTask()
        {
            current = this;
            var function = gameplay.GetType("Sims3.Gameplay.Function", true);
            var task = gameplay.GetType("Sims3.Gameplay.OneShotFunctionTask", true)
                .GetConstructor(new[] { function });
            var add = simInterface.GetType("Sims3.SimIFace.Simulator", true)
                .GetMethod("AddObject", new[] { typeof(object) });
            if (task == null || add == null)
                throw new MissingMethodException("Sims3.Gameplay.OneShotFunctionTask or Simulator.AddObject");
            var entry = Delegate.CreateDelegate(function, typeof(LiveDeath).GetMethod("RunTask", Static));
            add.Invoke(null, new[] { task.Invoke(new object[] { entry }) });
        }

        private static void RunTask()
        {
            var request = current;
            if (request == null)
                return;
            try
            {
                request.Run();
            }
            catch (Exception error)
            {
                // The game's task drops every exception without a word.
                request.Report("the call failed: " + Unwrap(error));
                throw;
            }
        }

        private void Run()
        {
            object selected = gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true)
                .GetProperty("SelectedActor", Static).GetValue(null, null);
            var candidates = new List<object>();
            if (selected != null)
                candidates.Add(selected);
            foreach (object sim in Actors())
                if (!candidates.Contains(sim))
                    candidates.Add(sim);
            if (candidates.Count == 0)
            {
                Report("the household has no Sim in the world");
                return;
            }
            if (direct)
                Kill(candidates);
            else
                Drop(candidates[0]);
        }

        private void Drop(object sim)
        {
            object position = Get(sim, "Position");
            var trigger = gameplay.GetType("Sims3.Gameplay.Objects.Miscellaneous.Meteor", true)
                .GetMethod("TriggerMeteorEvent", new[] { position.GetType() });
            if (trigger == null)
                throw new MissingMethodException("Meteor", "TriggerMeteorEvent");
            Report("Meteor.TriggerMeteorEvent at " + position + ", " + Name(sim));
            trigger.Invoke(null, new[] { position });
            Report("Meteor.TriggerMeteorEvent returned");
        }

        private void Kill(List<object> candidates)
        {
            foreach (object sim in candidates)
            {
                string refusal = Refusal(sim);
                if (refusal != null)
                {
                    Report(Name(sim) + " cannot be killed: " + refusal);
                    continue;
                }
                var deathType = gameplay.GetType("Sims3.Gameplay.CAS.SimDescription", true)
                    .GetNestedType("DeathType", BindingFlags.Public);
                var kill = sim.GetType().GetMethod("Kill", new[] { deathType });
                if (kill == null)
                    throw new MissingMethodException(sim.GetType().FullName, "Kill");
                Report("Sim.Kill(Meteor) for " + Name(sim));
                object accepted = kill.Invoke(sim, new[] { Enum.Parse(deathType, "Meteor") });
                Report("Sim.Kill(Meteor) returned " + accepted);
                return;
            }
            Report("no Sim of the household can be killed");
        }

        // Logs a Sim only when the game's answer about it changes. A Sim with
        // a queued KillSim is refused, so an accepted Kill shows here too.
        private void Watch(long elapsed)
        {
            var present = new List<object>();
            foreach (object sim in Actors())
            {
                present.Add(sim);
                Note(sim, Refusal(sim));
            }
            foreach (object sim in new List<object>(states.Keys))
            {
                if (present.Contains(sim))
                    continue;
                states.Remove(sim);
                Report(Name(sim) + " left the household's Sims in the world");
            }
            WatchReapers();
            if (elapsed < nextCount)
                return;
            nextCount = checked(elapsed + minuteTicks);
            WatchGraves();
        }

        private void WatchGraves()
        {
            var query = simInterface.GetType("Sims3.SimIFace.Queries", true)
                .GetMethod("GetObjects", new[] { typeof(Type) });
            if (query == null)
                throw new MissingMethodException("Sims3.SimIFace.Queries", "GetObjects");
            var urnstone = gameplay.GetType("Sims3.Gameplay.Objects.Urnstone", true);
            var found = new HashSet<string>();
            var added = new List<string>();
            foreach (object grave in (IEnumerable)query.Invoke(null, new object[] { urnstone }) ?? new object[0])
            {
                string id = Id(grave);
                found.Add(id);
                if (graves == null || graves.Contains(id))
                    continue;
                object owner = Get(grave, "DeadSimsDescription");
                added.Add("a new urnstone 0x" + id + " of "
                    + (owner == null ? "nobody" : (string)Get(owner, "FullName")));
            }
            if (graves == null || found.Count != graves.Count)
                Report("urnstones in the world: " + found.Count);
            added.ForEach(Report);
            graves = found;
        }

        // A death that stops half way stops in one of these interactions.
        private void WatchReapers()
        {
            object service = gameplay.GetType("Sims3.Gameplay.Services.GrimReaper", true)
                .GetProperty("Instance", Static).GetValue(null, null);
            if (service == null)
                return;
            var find = Method(gameplay.GetType("Sims3.Gameplay.Services.ServiceSituation", true),
                "FindServiceSituationInvolving");
            foreach (object description in (IEnumerable)Get(service, "Pool"))
            {
                object reaper = Get(description, "CreatedSim");
                if (reaper == null)
                    continue;
                object situation = find.Invoke(null, new[] { reaper });
                bool dying = false;
                string state = "situation " + TypeName(situation == null ? null : Get(situation, "Child"))
                    + ", runs " + Reaping(Get(reaper, "CurrentInteraction"));
                foreach (object sim in Actors())
                {
                    if (!(bool)Get(Get(sim, "SimDescription"), "IsDead"))
                        continue;
                    dying = true;
                    state += ", " + Name(sim) + " runs " + TypeName(Get(sim, "CurrentInteraction"));
                    NoteScene(sim, true);
                }
                if (dying)
                    NoteScene(reaper, false);
                string known;
                if (reapers.TryGetValue(reaper, out known) && known == state)
                    continue;
                reapers[reaper] = state;
                Report("the reaper 0x" + Id(reaper) + ": " + state);
            }
        }

        // Reaping starts only when both Sims are ready. What each one waits
        // for is in its queue, its exit reasons and its synchronization.
        private void NoteScene(object sim, bool victim)
        {
            if (sceneLines > SceneLimit)
                return;
            object queue = Get(sim, "InteractionQueue");
            object kill = null;
            var entries = new List<string>();
            foreach (object entry in (IEnumerable)Get(queue, "InteractionList"))
            {
                object priority = Call(entry, "GetPriority");
                entries.Add(entry.GetType().Name + " " + Get(priority, "Level") + "/" + Get(priority, "Value")
                    + ((bool)Get(entry, "Cancelled") ? " cancelled" : "") + ((bool)Get(entry, "MustRun") ? " must-run" : ""));
                if (kill == null && entry.GetType().FullName == "Sims3.Gameplay.Objects.Urnstone+KillSim")
                    kill = entry;
            }
            object target = Get(sim, "SynchronizationTarget");
            string scene = "queue [" + string.Join(", ", entries.ToArray()) + "], head "
                + ((bool)Get(queue, "mIsHeadInteractionLocked") ? "locked" : "unlocked")
                + ", runs " + ShortName(Get(queue, "RunningInteraction"))
                + ", moves to " + ShortName(Get(queue, "TransitionInteraction"))
                + ", exit reasons " + Get(sim, "ExitReason")
                + ", sync " + Get(sim, "SynchronizationLevel") + " " + Get(sim, "SynchronizationRole")
                + " with " + (target == null ? "nobody" : Name(target))
                + (victim ? ", " + Stage(sim, kill) : "");
            string known;
            if (scenes.TryGetValue(sim, out known) && known == scene)
                return;
            scenes[sim] = scene;
            Report(++sceneLines > SceneLimit ? "the scene changes too often to be named further"
                : Name(sim) + " scene: " + scene);
        }

        // KillSim offers the reaction before its animation and the reaping
        // after it, then loops until a higher priority ends it.
        private string Stage(object sim, object kill)
        {
            if (kill == null)
                return "no KillSim in the queue";
            if (!(bool)Get(kill, "CancelDeath"))
                return "KillSim after its loop";
            if (Offers(sim, "Sims3.Gameplay.Services.GrimReaperSituation+ReapSoul"))
                return "KillSim in its loop";
            return Offers(sim, "Sims3.Gameplay.Actors.Sim+DeathReaction")
                ? "KillSim in its death animation" : "KillSim before its death animation";
        }

        private static bool Offers(object sim, string interaction)
        {
            foreach (object offer in (IEnumerable)Get(sim, "Interactions"))
            {
                var definition = Get(offer, "InteractionDefinition").GetType();
                if (definition.DeclaringType != null && definition.DeclaringType.FullName == interaction)
                    return true;
            }
            return false;
        }

        private static string ShortName(object value)
        {
            return value == null ? "nothing" : value.GetType().Name;
        }

        // The reaper may turn to the same victim again, so the target is named.
        private string Reaping(object interaction)
        {
            string name = TypeName(interaction);
            if (!gameplay.GetType("Sims3.Gameplay.Services.GrimReaperSituation", true)
                .GetNestedType("ReapSoul").IsInstanceOfType(interaction))
                return name;
            object target = Get(interaction, "Target");
            return name + " of " + (target == null ? "nobody" : Name(target))
                + " (" + Get(interaction, "mDeathProgress") + ")";
        }

        private static string TypeName(object value)
        {
            return value == null ? "nothing" : value.GetType().FullName;
        }

        private void Note(object sim, string refusal)
        {
            string state = (refusal == null ? "can be killed" : "cannot be killed: " + refusal)
                + ", death style " + Get(Get(sim, "SimDescription"), "DeathStyle")
                + ((bool)Get(sim, "InWorld") ? "" : ", taken out of the world");
            string known;
            if (states.TryGetValue(sim, out known) && known == state)
                return;
            states[sim] = state;
            Report(Name(sim) + " " + state);
        }

        // Null when the game would accept Kill.
        private string Refusal(object sim)
        {
            if ((bool)Call(sim, "CanBeKilled"))
                return null;
            var description = Get(sim, "SimDescription");
            if (IsImaginary(sim))
                return "an imaginary friend that is not real";
            object role = Get(description, "AssignedRole");
            if (role != null && gameplay.GetType("Sims3.Gameplay.Roles.NPCAnimal", true).IsInstanceOfType(role))
                return "an animal with a role";
            object occult = Get(sim, "OccultManager");
            var hasOccult = Method(occult.GetType(), "HasOccultType");
            if ((bool)hasOccult.Invoke(occult,
                new[] { Enum.Parse(hasOccult.GetParameters()[0].ParameterType, "TimeTraveler") }))
                return "a time traveler";
            if (Ask("Sims3.Gameplay.Situations.HolographicProjectionSituation", "IsSimHolographicallyProjected", sim))
                return "a holographic projection";
            if ((bool)Get(description, "IsPregnant"))
                return "pregnant";
            if ((bool)Get(description, "IsGhost"))
                return "a ghost";
            object queue = Get(sim, "InteractionQueue");
            if (queue == null)
                return "no interaction queue";
            var killSim = gameplay.GetType("Sims3.Gameplay.Objects.Urnstone", true)
                .GetNestedType("KillSim", BindingFlags.Public | BindingFlags.NonPublic);
            object definition = killSim.GetField("Singleton", Static).GetValue(null);
            var queued = Array.Find(queue.GetType().GetMethods(), method =>
                method.Name == "HasInteractionOfType" && method.GetParameters().Length == 1
                && method.GetParameters()[0].ParameterType.IsInstanceOfType(definition));
            if (queued == null)
                throw new MissingMethodException(queue.GetType().FullName, "HasInteractionOfType");
            if ((bool)queued.Invoke(queue, new[] { definition }))
                return "KillSim is already queued";
            if (Ask("Sims3.Gameplay.Services.ServiceSituation", "IsSimOnJob", sim)
                && !(bool)Get(description, "CanBeKilledOnJob"))
                return "a service Sim on the job";
            object lot = Get(sim, "LotCurrent");
            if ((bool)Get(lot, "IsWorldLot"))
                return "on the world lot, outside every lot";
            if ((bool)Get(sim, "IsNPC"))
                return "not selectable, with no selectable Sim on the lot";
            if ((bool)Get(lot, "IsDivingLot"))
                return "on a diving lot without diving";
            return "a condition this trace does not know";
        }

        private bool IsImaginary(object sim)
        {
            var type = gameplay.GetType("Sims3.Gameplay.ActorSystems.OccultImaginaryFriend", true);
            var arguments = new[] { sim, null };
            return (bool)Method(type, "TryGetOccultFromSim").Invoke(null, arguments)
                && !(bool)Get(arguments[1], "IsReal");
        }

        private bool Ask(string type, string method, object sim)
        {
            return (bool)Method(gameplay.GetType(type, true), method).Invoke(null, new[] { sim });
        }

        private IEnumerable Actors()
        {
            return (IEnumerable)Get(household, "AllActors");
        }

        // Only a script core replaced by an error trap has this event. The
        // original one shows its own window instead.
        private void ListenForScriptErrors()
        {
            var trap = scriptCore.GetType("ScriptCore.ExceptionTrap", false);
            errorField = trap == null ? null : trap.GetField("OnScriptError", Static);
            if (errorField == null)
            {
                Report("script errors are not reported: the script core has no ExceptionTrap");
                return;
            }
            errorListener = Delegate.CreateDelegate(errorField.FieldType, this,
                typeof(LiveDeath).GetMethod("ScriptError", Instance));
            errorField.SetValue(null, Delegate.Combine((Delegate)errorField.GetValue(null), errorListener));
        }

        private void ScriptError(object proxy, Exception error)
        {
            object target = proxy == null ? null : Get(proxy, "Target");
            Report("script error in " + (target == null ? "an unknown script" : target.GetType().FullName)
                + ": " + error);
        }

        private static string Name(object sim)
        {
            object description = Get(sim, "SimDescription");
            return (description == null ? "a removed Sim" : Get(description, "FullName")) + " 0x" + Id(sim);
        }

        private static string Id(object sim)
        {
            object id = Get(sim, "ObjectId");
            return ((ulong)id.GetType().GetField("mValue", Instance).GetValue(id)).ToString("X16");
        }

        private static object Call(object target, string name)
        {
            var method = target.GetType().GetMethod(name, Type.EmptyTypes);
            if (method == null)
                throw new MissingMethodException(target.GetType().FullName, name);
            return method.Invoke(target, null);
        }

        private static MethodInfo Method(Type type, string name)
        {
            var method = type.GetMethod(name, Instance | Static);
            if (method == null)
                throw new MissingMethodException(type.FullName, name);
            return method;
        }

        // A property or a field, whichever the game declares.
        private static object Get(object target, string name)
        {
            var type = target.GetType();
            for (var level = type; level != null; level = level.BaseType)
            {
                var property = level.GetProperty(name, Instance | BindingFlags.DeclaredOnly);
                if (property != null && property.GetIndexParameters().Length == 0)
                    return property.GetValue(target, null);
                var field = level.GetField(name, Instance | BindingFlags.DeclaredOnly);
                if (field != null)
                    return field.GetValue(target);
            }
            throw new MissingMemberException(type.FullName, name);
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
