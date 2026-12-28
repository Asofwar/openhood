using System;
using System.Collections.Generic;
using System.Reflection;

namespace OpenHood.Compat
{
    // What the events of the table share: conditions with a reason, the two
    // ways to run an interaction, and the ways to follow what began.
    internal static class LiveEventSteps
    {
        private const BindingFlags Fields =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        private const string Sim = "Actors.Sim";
        private const string Definition = "Interactions.InteractionDefinition";
        private const string Parameters = "Interactions.InteractionInstanceParameters";
        private const string Target = "Interfaces.IGameObject";
        private const string Actor = "Interfaces.IActor";
        private const string Priority = "Interactions.InteractionPriority";

        private static readonly LiveMember Installed = LiveMember.Method("GameUtils", "IsInstalled", "ProductVersion");
        private static readonly LiveMember OnVacation = LiveMember.Method("GameUtils", "IsOnVacation");
        internal static readonly LiveMember LotHome = LiveMember.Value(Sim, "LotHome");
        internal static readonly LiveMember LotId = LiveMember.Value("Core.Lot", "LotId");
        internal static readonly LiveMember LotCurrent = LiveMember.Value("Abstracts.GameObject", "LotCurrent");
        private static readonly LiveMember Destroyed = LiveMember.Value("Abstracts.ScriptObject", "HasBeenDestroyed");
        internal static readonly LiveMember Actors = LiveMember.Value("Core.LotManager", "Actors");
        internal static readonly LiveMember Buffs = LiveMember.Value(Sim, "BuffManager");
        internal static readonly LiveMember HasBuff =
            LiveMember.Method("ActorSystems.BuffManager", "HasElement", "ActorSystems.BuffNames");

        private static readonly LiveMember AllSituations = LiveMember.Value("Autonomy.Situation", "sAllSituations");
        private static readonly LiveMember Child = LiveMember.Value("Autonomy.Situation", "Child");
        private static readonly LiveMember Involved = LiveMember.Value("Autonomy.Situation", "SimsWithInteractions");

        internal static readonly LiveMember NewPriority =
            LiveMember.Constructor(Priority, "Interactions.InteractionPriorityLevel");
        private static readonly LiveMember NewPair =
            LiveMember.Constructor("Autonomy.InteractionObjectPair", Definition, Target);
        private static readonly LiveMember NewParameters = LiveMember.Constructor(Parameters,
            "Autonomy.InteractionObjectPair", Actor, Priority, "Boolean", "Boolean");
        private static readonly LiveMember HitOf = LiveMember.Value(Parameters, "mGameObjectHit");
        private static readonly LiveMember TestOf = LiveMember.Method(Definition, "Test",
            "&" + Parameters, "&GreyedOutTooltipCallback");
        private static readonly LiveMember CreateFrom = LiveMember.Method(Definition,
            "CreateInstanceFromParameters", "&" + Parameters);
        private static readonly LiveMember RunNow =
            LiveMember.Method("Interactions.InteractionInstance", "RunInteraction");
        private static readonly LiveMember Queue = LiveMember.Value(Sim, "InteractionQueue");
        private static readonly LiveMember Queued = LiveMember.Value("ActorSystems.InteractionQueue", "InteractionList");
        private static readonly LiveMember AddToQueue = LiveMember.Method("ActorSystems.InteractionQueue", "Add",
            "Interactions.InteractionInstance");

        // Letters and digits only, so old-age, OldAge and "Old Age" are one name.
        internal static string Plain(string text)
        {
            return new string(Array.FindAll(text.ToCharArray(), char.IsLetterOrDigit)).ToLowerInvariant();
        }

        internal static string Choose(LiveEvent run, IEnumerable<string> names, string missing)
        {
            var known = new List<string>(names);
            string wanted = Plain(run.Argument ?? missing ?? "");
            // The names of lots begin with their pack: "EP8_Festival".
            string found = known.Find(name => Plain(name) == wanted)
                ?? known.Find(name => name.StartsWith("EP", StringComparison.Ordinal)
                    && Plain(name.Substring(name.IndexOf('_') + 1)) == wanted);
            if (found == null)
                throw run.Refuse((run.Argument == null ? "it takes an argument" : "'" + run.Argument + "' is unknown")
                    + "; known are " + string.Join(", ", known.ToArray()));
            return found;
        }

        // The constant of an enumeration the argument names.
        internal static object Choose(LiveEvent run, string type, string missing)
        {
            var values = run.Game.Type(type);
            return Enum.Parse(values, Choose(run, Enum.GetNames(values), missing));
        }

        internal static void Require(LiveEvent run, bool condition, string reason)
        {
            if (!condition)
                throw run.Refuse(reason);
        }

        internal static void Pack(LiveEvent run, string pack)
        {
            Require(run, (bool)run.Game.Call(Installed, null, pack), "expansion " + pack + " is not installed");
        }

        internal static void AtHome(LiveEvent run)
        {
            Require(run, !(bool)run.Game.Call(OnVacation, null), "the household is on vacation");
        }

        internal static object Selected(LiveEvent run)
        {
            object sim = run.Game.Selected;
            Require(run, sim != null, "the household has no Sim in the world");
            return sim;
        }

        internal static object Home(LiveEvent run)
        {
            object lot = run.Game.Get(LotHome, Selected(run));
            Require(run, lot != null, "the household has no home lot in this town");
            return lot;
        }

        internal static ulong Id(LiveEvent run, object lot)
        {
            return (ulong)run.Game.Get(LotId, lot);
        }

        internal static bool Has(LiveEvent run, object sim, object buff)
        {
            return (bool)run.Game.Call(HasBuff, run.Game.Get(Buffs, sim), buff);
        }

        // Asks an interaction of the game whether it may run as the player's
        // choice in the menu. Gives its parameters; null is a refusal in answer.
        internal static object Ask(LiveEvent run, object definition, object target, object actor, object hit,
            out string answer)
        {
            var game = run.Game;
            object pair = game.Call(NewPair, null, definition, target);
            object parameters = game.Call(NewParameters, null, pair, actor,
                game.Call(NewPriority, null, "UserDirected"), false, true);
            if (hit != null)
                game.Set(HitOf, parameters, hit);
            // The test fills in the tooltip and may change the parameters.
            var test = new[] { parameters, null };
            answer = game.Call(TestOf, definition, test).ToString();
            if (answer.StartsWith("Pass"))
                return test[0];
            answer = "the game's own test of " + Owner(definition) + " answers " + answer + Tooltip(test[1]);
            return null;
        }

        // Runs the interaction when its test allows it. Null is a refusal in answer.
        internal static object TryInteract(LiveEvent run, object definition, object target, object actor, object hit,
            out string answer)
        {
            var game = run.Game;
            object parameters = Ask(run, definition, target, actor, hit, out answer);
            if (parameters == null)
                return null;
            object instance = game.Call(CreateFrom, definition, new[] { parameters });
            Require(run, instance != null, Owner(definition) + " made no interaction");
            if (!game.Type("Interactions.IImmediateInteraction").IsInstanceOfType(instance))
                Enqueue(run, instance, actor);
            else if (!(bool)game.Call(RunNow, instance))
                throw run.Refuse(Owner(definition) + " passed its test, ran and returned False");
            return instance;
        }

        // For an interaction whose test wants the player's click.
        internal static object Create(LiveEvent run, object definition, object target, object actor)
        {
            var game = run.Game;
            object pair = game.Call(NewPair, null, definition, target);
            object instance = game.Call(CreateFrom, definition, game.Call(NewParameters, null, pair, actor,
                game.Call(NewPriority, null, "UserDirected"), false, true));
            Require(run, instance != null, Owner(definition) + " made no interaction");
            return instance;
        }

        internal static void Enqueue(LiveEvent run, object instance, object actor)
        {
            Require(run, (bool)run.Game.Call(AddToQueue, run.Game.Get(Queue, actor), instance),
                "the queue of " + run.Game.Name(actor) + " did not take " + instance.GetType().Name);
        }

        internal static object Interact(LiveEvent run, LiveMember singleton, object target, object actor)
        {
            string answer;
            object instance = TryInteract(run, run.Game.Get(singleton), target, actor, null, out answer);
            Require(run, instance != null, answer);
            return instance;
        }

        // The definition is a private class of its interaction.
        internal static string Owner(object definition)
        {
            var type = definition.GetType();
            return (type.DeclaringType ?? type).Name;
        }

        private static string Tooltip(object callback)
        {
            var text = callback as Delegate;
            if (text == null)
                return "";
            try
            {
                return " (" + text.DynamicInvoke() + ")";
            }
            catch (Exception)
            {
                return " (its tooltip cannot be read)";
            }
        }

        // The object lives until the game destroys it. A new one can follow it.
        internal static void Objects(LiveEvent run, string type, Action start, string missing, string detail = "")
        {
            var game = run.Game;
            var known = new HashSet<object>(game.Objects(type));
            start();
            Func<List<object>> added = () => new List<object>(game.Objects(type)).FindAll(item => !known.Contains(item));
            Require(run, added().Count != 0, missing);
            string name = type.Substring(type.LastIndexOf('.') + 1);
            run.Follow(null, () =>
            {
                int count = added().Count;
                return count == 0 ? run.End("no new " + name + " is left") : count + " new " + name + " in the world" + detail;
            });
        }

        internal static bool IsDestroyed(LiveEvent run, object target)
        {
            return run.Game.Is(Destroyed, target);
        }

        // Situations the call began, until the last of them is over. Some
        // begin later: pending names what the game waits for, null means none.
        // Where others of the type can begin meanwhile, own picks those of the event.
        internal static void Situations(LiveEvent run, string type, Action start, Func<string> pending,
            Predicate<object> own = null, bool running = false)
        {
            var game = run.Game;
            var kind = game.Type(type);
            var known = new HashSet<object>(running ? new List<object>() : LiveGame.Items(game.Get(AllSituations)));
            var seen = new List<object>();
            start();
            Func<List<object>> active = () =>
            {
                var found = LiveGame.Items(game.Get(AllSituations))
                    .FindAll(item => kind.IsInstanceOfType(item) && !known.Contains(item)
                        && (own == null || own(item)));
                foreach (object item in found)
                    if (!seen.Contains(item))
                        seen.Add(item);
                return found;
            };
            Require(run, active().Count != 0 || pending != null, "the game began no " + kind.Name);
            run.Follow(() => seen.ConvertAll(item => Members(game, item)).SelectMany(), () =>
            {
                var found = active();
                if (found.Count != 0)
                    return string.Join(", ", found.ConvertAll(item => Stage(game, item)).ToArray());
                return seen.Count == 0 ? pending() : run.End("the last " + kind.Name + " is over");
            });
        }

        internal static object Situation(LiveEvent run, string type)
        {
            return LiveGame.Items(run.Game.Get(AllSituations)).Find(run.Game.Type(type).IsInstanceOfType);
        }

        // Situations of the class in the argument that began earlier, for
        // example before the session was saved.
        internal static void Running(LiveEvent run)
        {
            var names = LiveGame.Items(run.Game.Get(AllSituations)).ConvertAll(item => item.GetType().Name);
            Require(run, names.Count != 0, "no situation goes on");
            string name = Choose(run, new HashSet<string>(names), null);
            Situations(run, "Autonomy.Situation", () => { }, null, item => item.GetType().Name == name, true);
        }

        private static List<object> SelectMany(this List<List<object>> lists)
        {
            var all = new List<object>();
            lists.ForEach(all.AddRange);
            return all;
        }

        // A situation is in one state at a time, and a state can have its own.
        private static string Stage(LiveGame game, object situation)
        {
            string stage = situation.GetType().Name;
            for (object child = game.Get(Child, situation); child != null; child = game.Get(Child, child))
                stage += "/" + child.GetType().Name;
            return stage;
        }

        // The Sims a situation keeps in its own fields and those it gave an interaction.
        private static List<object> Members(LiveGame game, object situation)
        {
            var sim = game.Type(Sim);
            var sims = LiveGame.Items(game.Get(Involved, situation));
            for (var level = situation.GetType(); level != null; level = level.BaseType)
                foreach (var field in level.GetFields(Fields))
                {
                    if (sim.IsAssignableFrom(field.FieldType))
                        sims.Add(field.GetValue(situation));
                    else if (typeof(IEnumerable<>).MakeGenericType(sim).IsAssignableFrom(field.FieldType))
                        sims.AddRange(LiveGame.Items(field.GetValue(situation)));
                }
            return sims.FindAll(item => item != null);
        }

        // Interactions of one type that the call put into the queue of any Sim.
        // The action over runs once they are gone.
        internal static void Interactions(LiveEvent run, string type, Action start, Action over = null)
        {
            var game = run.Game;
            var kind = game.Type(type);
            Func<Dictionary<object, object>> queued = () =>
            {
                var found = new Dictionary<object, object>();
                foreach (object sim in LiveGame.Items(game.Get(Actors)))
                    foreach (object item in Entries(game, sim))
                        if (kind.IsInstanceOfType(item))
                            found[item] = sim;
                return found;
            };
            var known = queued();
            start();
            var added = queued();
            foreach (object item in known.Keys)
                added.Remove(item);
            Require(run, added.Count != 0, "the game queued no " + kind.Name);
            run.Follow(() => added.Values, () =>
            {
                var now = queued();
                var left = new List<string>();
                foreach (var item in added)
                    if (now.ContainsKey(item.Key))
                        left.Add(game.Name(item.Value) + (ReferenceEquals(Entries(game, item.Value)[0], item.Key)
                            ? " runs " : " waits for ") + kind.Name);
                if (left.Count == 0 && over != null)
                    over();
                return left.Count == 0 ? run.End(kind.Name + " left the queue") : string.Join(", ", left.ToArray());
            });
        }

        internal static List<object> Entries(LiveGame game, object sim)
        {
            object queue = game.Get(Queue, sim);
            return queue == null ? new List<object>() : LiveGame.Items(game.Get(Queued, queue));
        }
    }
}
