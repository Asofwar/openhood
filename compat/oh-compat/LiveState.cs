using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;

namespace OpenHood.Compat
{
    // Names the active actor, its household and the game state of a live
    // session, and logs one line whenever one of them changes. The speed goes
    // into the line but causes none, except one line for each pause. A quiet
    // step costs four getters. It only reads the game's own state.
    internal sealed class LiveState
    {
        private const string Prefix = "LIVE_STATE ";
        // The event of a pressed trigger in the original UI.
        private const uint TriggerDown = 24;
        private const string NoDialog = "no open dialog";
        private const int DialogSteps = 60;
        private const BindingFlags Static =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
        private const BindingFlags Instance =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        private readonly Assembly gameplay;
        private readonly object savedHousehold;
        private readonly Action<string> log;
        private readonly Func<object> selectedActor;
        private readonly Func<object> activeHousehold;
        private readonly Func<object> subState;
        private readonly Func<bool> isFollowed;
        private readonly Func<long> speed;
        private Func<object> worldLoading;
        private Func<bool> householdLoading;
        private object home;
        private object actor;
        private object household;
        private object sub;
        private string mode;
        private string before;
        private string now;
        private long since;
        private long lastSpeed;
        private bool standing;
        private string dialogs;
        private int pausedSteps;
        private bool failed;

        // A new game has no saved household. Its first one is chosen in the session.
        internal LiveState(Assembly gameplay, object savedHousehold, Func<long> speed, Action<string> log)
        {
            this.gameplay = gameplay;
            this.savedHousehold = savedHousehold;
            this.speed = speed;
            this.log = log;
            selectedActor = Getter(gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true), "get_SelectedActor");
            activeHousehold = Getter(gameplay.GetType("Sims3.Gameplay.CAS.Household", true), "get_ActiveHousehold");
            subState = Getter(gameplay.GetType("Sims3.Gameplay.GameStates", true), "GetInWorldSubState");
            isFollowed = BindFollowed(gameplay, savedHousehold == null);
        }

        // False once the game has left for a main or sub state that an
        // interactive session cannot follow.
        internal bool IsFollowed
        {
            get { return isFollowed(); }
        }

        // True once the scripts are on their way from the world to the main menu.
        // They save before that. A game that quits goes through other states.
        internal bool LeavesForMenu
        {
            get
            {
                string main = MainState(gameplay);
                return main == "LeaveInWorld" || main == "ToMainMenu" || main == "MainMenu";
            }
        }

        // The world keeps its scene and calendar in these sub states, and the
        // game returns from them to live mode by itself. The town is one of
        // them because Create a Sim can be entered from it and returns there.
        private static readonly string[] Followed =
        {
            "LiveMode", "BuildMode", "BuyMode", "BlueprintMode", "EditTown", "CASFullMode", "CASDresserMode",
            "CASMirrorMode", "CASTattooMode", "CASStylistMode", "CASTackMode", "CASCollarMode", "CASSurgeryFaceMode",
            "CASSurgeryBodyMode", "CASMermaidMode", "CABotMode", "CABEditMode"
        };

        // The state machine can stand between two sub states for some frames.
        // The session then goes on when the next one is followed too.
        // Only a new game waits in the choice of a household. After a save the
        // game goes there when it gives the household up, and the session ends.
        internal static Func<bool> BindFollowed(Assembly gameplay, bool newGame)
        {
            var isLive = SavedProfileFrameDriver.BindLiveState(gameplay);
            var subState = Getter(gameplay.GetType("Sims3.Gameplay.GameStates", true), "GetInWorldSubState");
            return () =>
            {
                if (isLive())
                    return true;
                object sub = subState();
                string name = sub != null ? SubStateName(gameplay, sub)
                    : MainState(gameplay) == "InWorld" ? NextSubState(gameplay) : null;
                return Array.IndexOf(Followed, name) >= 0 || newGame && name == "PlayFlow";
            };
        }

        // 1 while one of the two loading screens stands, 2 without an active
        // household, 0 when the game can be played. A world loads behind the
        // first screen, a household chosen in the town behind the second.
        internal long PlayObstacle()
        {
            if (householdLoading == null)
            {
                worldLoading = Getter(UiType("Sims3.UI.LoadingScreenController"), "get_Instance");
                var type = UiType("Sims3.UI.GameEntry.MiniLoad");
                var loading = type.GetMethod("get_Loading", Static, null, Type.EmptyTypes, null);
                if (loading == null)
                    throw new MissingMethodException(type.FullName, "get_Loading");
                householdLoading = (Func<bool>)Delegate.CreateDelegate(typeof(Func<bool>), loading);
            }
            return worldLoading() != null || householdLoading() ? 1 : activeHousehold() == null ? 2 : 0;
        }

        // Called between frames on the driver thread. Never throws: a trace
        // must not end the session it explains.
        internal void Observe(long ticks)
        {
            try
            {
                Read(ticks);
                failed = false;
            }
            catch (Exception error)
            {
                if (!failed)
                    log(Prefix + "tick=" + ticks + " cannot be read: " + error.GetBaseException().Message);
                failed = true;
            }
        }

        // The current state for an error message, with the one it replaced.
        internal string Describe(long ticks)
        {
            Observe(ticks);
            return (before == null ? "" : "before: " + before + "; ") + "now: " + (now == null ? "unknown" : now + ", speed " + lastSpeed)
                + ", since tick " + since;
        }

        private void Read(long ticks)
        {
            long previousSpeed = lastSpeed;
            lastSpeed = speed();
            ReadChange(ticks, previousSpeed);

            // A dialog of the game can wait here for a player who is away.
            bool stands = lastSpeed == 0;
            if (stands && !standing)
            {
                dialogs = Fact(OpenDialogs);
                pausedSteps = 0;
                log(Prefix + "tick=" + ticks + " the session stands paused at speed level 0 since tick " + ticks
                    + ", household " + HouseholdLabel(household) + ", " + dialogs);
            }
            // Another dialog can open while the clock still stands. The
            // registry holds every window, so it is not read at each step.
            else if (stands && ++pausedSteps % DialogSteps == 0)
            {
                string open = Fact(OpenDialogs);
                if (open != dialogs && open != NoDialog)
                    log(Prefix + "tick=" + ticks + " the same pause now has " + open);
                dialogs = open;
            }
            standing = stands;
        }

        // The original UI keeps no list of its dialogs. Each open one handles
        // the trigger event of its window, so its handler leads to it.
        private static string OpenDialogs()
        {
            Type manager = UiType("Sims3.UI.UIManager");
            var dialogs = new List<string>();
            var windows = (IDictionary)Field(manager, "mEventRegistry", Static).GetValue(null);
            foreach (object window in windows.Values)
            {
                object trigger = ((IDictionary)Value(window, "EventTypesAndCallbacks"))[TriggerDown];
                if (trigger == null)
                    continue;
                foreach (Delegate handler in (IEnumerable)Value(trigger, "mEventHandlers"))
                    if (handler.Target != null && IsDialog(handler.Target.GetType()))
                        dialogs.Add(handler.Target.GetType().Name);
            }
            return dialogs.Count == 0 ? NoDialog : "open dialogs: " + string.Join(", ", dialogs.ToArray());
        }

        private static Type UiType(string name)
        {
            Type type = null;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
                type = type ?? assembly.GetType(name, false);
            if (type == null)
                throw new TypeLoadException(name);
            return type;
        }

        private static bool IsDialog(Type type)
        {
            while (type != null && type.FullName != "Sims3.UI.ModalDialog")
                type = type.BaseType;
            return type != null;
        }

        private void ReadChange(long ticks, long previousSpeed)
        {
            object newActor = selectedActor();
            object newHousehold = activeHousehold();
            object newSub = subState();
            // Sub states are single objects, so the name is read once for each.
            string newMode = newSub != null && ReferenceEquals(newSub, sub) ? mode : Mode(newSub);
            bool first = now == null;
            if (!first && ReferenceEquals(newActor, actor) && ReferenceEquals(newHousehold, household)
                && newMode == mode)
                return;

            string label = "actor " + ActorLabel(newActor) + ", household " + HouseholdLabel(newHousehold)
                + ", state " + newMode;
            if (first)
            {
                home = savedHousehold == null ? null : Value(savedHousehold, "LotHome");
                log(Prefix + "tick=" + ticks + " starts with " + label + ", speed " + lastSpeed);
            }
            else
            {
                before = now + ", speed " + previousSpeed;
                string reasons = Reasons(ReferenceEquals(newActor, actor) ? null : actor);
                log(Prefix + "tick=" + ticks + " from " + before + " to " + label + ", speed " + lastSpeed
                    + (reasons.Length == 0 ? "" : "; reason: " + reasons));
            }
            actor = newActor;
            household = newHousehold;
            sub = newSub;
            mode = newMode;
            now = label;
            since = ticks;
        }

        private string Mode(object newSub)
        {
            if (newSub != null)
                return "InWorld/" + SubStateName(gameplay, newSub);
            // Between two sub states the game already names the next one.
            string main = MainState(gameplay);
            return main != "InWorld" ? main : "InWorld/None, next " + NextSubState(gameplay);
        }

        private static string SubStateName(Assembly gameplay, object sub)
        {
            return Enum.ToObject(gameplay.GetType("Sims3.Gameplay.InWorldState+SubState", true),
                Value(sub, "StateId")).ToString();
        }

        private static string MainState(Assembly gameplay)
        {
            var game = gameplay.GetType("Sims3.Gameplay.GameStates", true);
            object machine = Value(Field(game, "sSingleton", Static).GetValue(null), "mStateMachine");
            return Enum.ToObject(gameplay.GetType("Sims3.Gameplay.GameState", true),
                Value(machine, "CurStateId")).ToString();
        }

        private static string NextSubState(Assembly gameplay)
        {
            return gameplay.GetType("Sims3.Gameplay.GameStates", true)
                .GetProperty("NextInWorldStateId", Static).GetValue(null, null).ToString();
        }

        private static string ActorLabel(object sim)
        {
            if (sim == null)
                return "none";
            ulong id = (ulong)Value(Value(sim, "ObjectId"), "mValue");
            return id.ToString("X16") + " " + Fact(() => (string)Value(sim, "Name"));
        }

        private string HouseholdLabel(object value)
        {
            if (value == null)
                return "none";
            return Fact(() => (string)Value(value, "Name")) + " ("
                + (savedHousehold == null ? "" : ReferenceEquals(value, savedHousehold) ? "saved, " : "not the saved one, ")
                + Fact(() => Value(value, "NumMembers").ToString()) + " members)";
        }

        // What the game itself says about the change. Nothing here is a guess
        // about the script that made it.
        private string Reasons(object lostActor)
        {
            var reasons = new List<string>();
            Action<Func<string>> add = read =>
            {
                string reason = Fact(read);
                if (reason != null)
                    reasons.Add(reason);
            };
            if (lostActor != null)
            {
                add(() => (bool)Value(lostActor, "HasBeenDestroyed") ? "the previous actor is destroyed" : null);
                add(() =>
                {
                    object description = Value(lostActor, "SimDescription");
                    if (description == null)
                        return "the previous actor has no description";
                    string death = Value(description, "DeathStyle").ToString();
                    return ((bool)Value(description, "IsNeverSelectable")
                        ? "the previous actor can no longer be selected, death style " + death
                        : death == "None" ? null : "the previous actor has death style " + death);
                });
            }
            add(() => savedHousehold == null || ReferenceEquals(Value(savedHousehold, "LotHome"), home)
                ? null : "the saved household left its home lot");
            add(() =>
            {
                string family = gameplay.GetType("Sims3.Gameplay.Services.ServiceSituation", true)
                    .GetProperty("LeavingToFamilySelection", Static).GetValue(null, null).ToString();
                return family == "NoGo" ? null : "the game leaves for family selection: " + family;
            });
            add(ServicesAtHome);
            return string.Join("; ", reasons.ToArray());
        }

        private string ServicesAtHome()
        {
            if (home == null)
                return null;
            var names = new List<string>();
            var services = (IEnumerable)gameplay.GetType("Sims3.Gameplay.Services.Services", true)
                .GetProperty("AllServices", Static).GetValue(null, null);
            foreach (object service in services)
            {
                var assigned = service.GetType().GetMethod("IsAnySimAssignedToLot", Instance, null,
                    new[] { home.GetType() }, null);
                if (assigned == null)
                    throw new MissingMethodException(service.GetType().FullName, "IsAnySimAssignedToLot");
                if ((bool)assigned.Invoke(service, new[] { home }))
                    names.Add(Value(service, "ServiceType").ToString());
            }
            return names.Count == 0 ? null
                : string.Join(", ", names.ToArray()) + " is assigned to the saved home lot";
        }

        private static string Fact(Func<string> read)
        {
            try
            {
                return read();
            }
            catch (Exception error)
            {
                return "unreadable (" + error.GetBaseException().Message + ")";
            }
        }

        private static Func<object> Getter(Type type, string name)
        {
            var method = type.GetMethod(name, Static, null, Type.EmptyTypes, null);
            if (method == null || method.ReturnType.IsValueType)
                throw new MissingMethodException(type.FullName, name);
            return (Func<object>)Delegate.CreateDelegate(typeof(Func<object>), method);
        }

        private static object Value(object target, string name)
        {
            // An override hides the property of the same name in its base type.
            for (var type = target.GetType(); type != null; type = type.BaseType)
            {
                var property = type.GetProperty(name, Instance | BindingFlags.DeclaredOnly);
                if (property != null && property.GetGetMethod(true) != null)
                    return property.GetValue(target, null);
                var field = type.GetField(name, Instance | BindingFlags.DeclaredOnly);
                if (field != null)
                    return field.GetValue(target);
            }
            throw new MissingMemberException(target.GetType().FullName, name);
        }

        private static FieldInfo Field(Type type, string name, BindingFlags flags)
        {
            var field = type.GetField(name, flags);
            if (field == null)
                throw new MissingFieldException(type.FullName, name);
            return field;
        }
    }
}
