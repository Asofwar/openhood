using System;
using System.Collections.Generic;
using System.Reflection;

namespace OpenHood.Compat
{
    // One name a developer can ask for: which part of the game it belongs to,
    // what the game needs for it, and the game's own entry point.
    internal sealed class LiveEventEntry
    {
        internal readonly string Name;
        internal readonly int Section;
        internal readonly string Needs;
        internal readonly Action<LiveEvent> Start;
        // Set for an event of a state whose clock stands: it starts when the
        // game is ready for it, not at a minute.
        internal readonly Func<LiveGame, bool> Ready;

        internal LiveEventEntry(string name, int section, string needs, Action<LiveEvent> start,
            Func<LiveGame, bool> ready = null)
        {
            Ready = ready;
            Name = name;
            Section = section;
            Needs = needs;
            Start = start;
        }
    }

    // The game, or a condition it states, does not allow the event now.
    internal sealed class LiveEventRefusal : Exception
    {
        internal LiveEventRefusal(string reason) : base(reason)
        {
        }
    }

    // One requested event from its minute to its end.
    internal sealed class LiveEvent
    {
        // An event that changes its state all the time must not fill the log.
        private const int StateLimit = 60;

        private enum Step { Waiting, Starting, Running, Over }

        internal readonly LiveGame Game;
        internal readonly string Argument;
        internal readonly long Minute;
        private readonly LiveEventEntry entry;
        private readonly string title;
        private readonly Action<string> log;
        private readonly List<string> names = new List<string>();
        private Step step;
        private long started;
        private string last;
        private string end;
        private int changes;
        private ulong focus;
        private Func<IEnumerable<object>> sims;
        private Func<string> state;

        // Runs an action in a script task of the game. Set by the requests.
        internal Action<LiveEvent, Action> Tasks { private get; set; }

        // The state is read each frame, for an event that stops the clock.
        internal bool EachFrame { get; private set; }

        internal LiveEvent(LiveGame game, LiveEventEntry entry, int number, string request, string argument,
            long minute, Action<string> log)
        {
            Game = game;
            Argument = argument;
            Minute = minute;
            this.entry = entry;
            this.log = log;
            title = number + " " + request;
            last = entry.Ready == null ? "not due before minute " + minute : "the game was not ready for it";
        }

        internal bool IsDue(long minute)
        {
            if (step != Step.Waiting || !(entry.Ready == null ? minute >= Minute : IsReady()))
                return false;
            step = Step.Starting;
            last = "the call of the game has not returned";
            return true;
        }

        // The last Sim that joined a running event beside the played one, or 0.
        internal ulong Focus
        {
            get { return step == Step.Running ? focus : 0; }
        }

        internal bool WaitsForGame
        {
            get { return entry.Ready != null; }
        }

        private bool IsReady()
        {
            try
            {
                return entry.Ready(Game);
            }
            catch (Exception error)
            {
                Fail(error);
                return false;
            }
        }

        // Stops the start of an event with the condition that failed.
        internal LiveEventRefusal Refuse(string reason)
        {
            return new LiveEventRefusal(reason + (entry.Needs == null ? "" : "; needs " + entry.Needs));
        }

        // The event runs. The state names what it does now; End gives the last one.
        internal void Follow(Func<IEnumerable<object>> sims, Func<string> state)
        {
            this.sims = sims;
            this.state = state;
        }

        internal void FollowFrames(Func<string> state)
        {
            this.state = state;
            EachFrame = true;
        }

        // A later step of a running event. Its calls may yield like the start.
        internal void InTask(Action action)
        {
            Tasks(this, () =>
            {
                if (step != Step.Running)
                    return;
                try
                {
                    action();
                }
                catch (Exception error)
                {
                    Fail(error);
                    throw;
                }
            });
        }

        internal string End(string reason)
        {
            end = reason;
            return null;
        }

        // Runs in a script task of the game.
        internal void Run(long minute)
        {
            try
            {
                entry.Start(this);
            }
            catch (Exception error)
            {
                var refusal = LiveGame.Unwrap(error) as LiveEventRefusal;
                if (refusal != null)
                {
                    Finish("EVENT_REFUSED", refusal.Message);
                    return;
                }
                // The game's task drops every exception without a word.
                Fail(error);
                throw;
            }
            // The session may have ended while the call was yielding.
            if (step != Step.Starting)
                return;
            step = Step.Running;
            started = minute;
            last = "the call of the game returned in game minute " + minute;
            string now;
            bool joined;
            if (!Read(out now, out joined))
                return;
            last = now;
            Report("EVENT_START", "in game minute " + minute + ": "
                + (last ?? end) + (names.Count == 0 ? "" : "; participants " + Participants));
            Close(minute);
        }

        internal void Fail(Exception error)
        {
            Finish("EVENT_FAILED", LiveGame.Unwrap(error).ToString());
        }

        internal void Observe(long minute)
        {
            if (step != Step.Running)
                return;
            string now;
            bool joined;
            if (!Read(out now, out joined))
                return;
            string before = last;
            last = now;
            if (now == null)
            {
                last = before;
                Close(minute);
            }
            else if ((now != before || joined) && ++changes <= StateLimit)
            {
                Report("EVENT_STATE", now + (joined ? "; participants " + Participants : "")
                    + (changes == StateLimit ? "; it changes too often to be named further" : ""));
            }
        }

        // The event goes on in the game when its state cannot be read, but
        // nothing follows it any more.
        private bool Read(out string now, out bool joined)
        {
            now = null;
            joined = false;
            try
            {
                now = state == null ? End("the game did it at once") : state();
                joined = Join();
                return true;
            }
            catch (Exception error)
            {
                Finish("EVENT_OPEN", "its state cannot be read: " + LiveGame.Unwrap(error)
                    + "; last seen: " + last);
                return false;
            }
        }

        // The session ends. Only what was already read is reported: the game
        // may have left the scene.
        internal void Stop()
        {
            if (step != Step.Over)
                Finish("EVENT_OPEN", last + (names.Count == 0 ? "" : "; participants " + Participants));
        }

        private void Close(long minute)
        {
            if (end != null)
                Finish("EVENT_END", "after " + (minute - started) + " game minutes: " + end
                    + (names.Count == 0 ? "" : "; participants " + Participants));
        }

        private string Participants
        {
            get { return string.Join(", ", names.ToArray()); }
        }

        private bool Join()
        {
            int known = names.Count;
            if (sims != null)
                foreach (object sim in sims())
                {
                    string name = sim == null ? null : Game.Name(sim);
                    if (name == null || names.Contains(name))
                        continue;
                    names.Add(name);
                    if (Game.IsOtherSim(sim))
                        focus = Game.Number(sim);
                }
            return names.Count != known;
        }

        private void Finish(string kind, string text)
        {
            if (step == Step.Over)
                return;
            step = Step.Over;
            Report(kind, text);
        }

        // One event is one line of the stage log.
        private void Report(string kind, string text)
        {
            log(LiveEvents.Prefix + kind + " " + title + " "
                + text.Replace("\r", "").Replace("\n", " | "));
        }
    }

    // Developer requests for events of the game in a live session. Each one
    // calls the game's own entry point at its game minute, and the game
    // decides what follows. A request the game refuses never ends the session.
    internal sealed class LiveEvents
    {
        internal const string Prefix = "OPENHOOD_LIVE_EVENT: ";

        private static LiveEvents current;

        private readonly LiveGame game;
        private readonly long minuteTicks;
        private readonly List<LiveEvent> events = new List<LiveEvent>();
        private readonly Queue<Action> due = new Queue<Action>();
        private long minute = -1;

        // The value is name[:argument][@minute], separated by commas. The host
        // has checked its form.
        internal LiveEvents(Assembly[] assemblies, object household, string requests, long minuteTicks,
            Action<string> log)
        {
            if (minuteTicks < 1)
                throw new ArgumentOutOfRangeException("minuteTicks");
            this.minuteTicks = minuteTicks;
            game = new LiveGame(assemblies, household);
            int number = 0;
            foreach (string request in requests.Split(','))
            {
                number++;
                string[] parts = request.Split('@');
                string[] name = parts[0].Split(new[] { ':' }, 2);
                var entry = LiveEventTable.Find(name[0]);
                if (entry == null)
                {
                    log(Prefix + "EVENT_REFUSED " + number + " " + request + " is no known event; known are "
                        + string.Join(", ", LiveEventTable.Names));
                    continue;
                }
                events.Add(new LiveEvent(game, entry, number, request, name.Length == 1 ? null : name[1],
                    parts.Length == 1 ? 1 : long.Parse(parts[1]), log) { Tasks = Start });
            }
        }

        // The assemblies a restored session has loaded; a missing one shows as
        // a missing type of the event that needs it.
        internal static LiveEvents Create(Assembly gameplay, object household, string requests, long minuteTicks,
            Action<string> log)
        {
            var assemblies = new List<Assembly> { gameplay };
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                string name = assembly.GetName().Name;
                if (name == "SimIFace" || name == "UI" || name == "Sims3GameplayObjects")
                    assemblies.Add(assembly);
            }
            return new LiveEvents(assemblies.ToArray(), household, requests, minuteTicks, log);
        }

        // Called between frames on the driver thread. Most events are looked at
        // once in a game minute.
        internal void Observe(long elapsed)
        {
            long now = elapsed / minuteTicks;
            bool next = now != minute;
            minute = now;
            foreach (var item in events)
            {
                if ((next || item.WaitsForGame) && item.IsDue(now))
                {
                    var started = item;
                    Start(started, () => started.Run(minute));
                }
                else if (next || item.EachFrame)
                {
                    item.Observe(now);
                }
            }
        }

        // The Sim to look at: the one of the last event that has any.
        internal ulong Focus
        {
            get
            {
                var last = events.FindLast(item => item.Focus != 0);
                return last == null ? 0 : last.Focus;
            }
        }

        // An event without its task is one failed event, not the end of the session.
        private void Start(LiveEvent item, Action action)
        {
            try
            {
                game.StartTask(typeof(LiveEvents).GetMethod("RunTask", BindingFlags.Static | BindingFlags.NonPublic));
                current = this;
                due.Enqueue(action);
            }
            catch (Exception error)
            {
                item.Fail(error);
            }
        }

        internal void Stop()
        {
            foreach (var item in events)
                item.Stop();
            due.Clear();
            if (ReferenceEquals(current, this))
                current = null;
        }

        private static void RunTask()
        {
            var requests = current;
            if (requests != null && requests.due.Count != 0)
                requests.due.Dequeue()();
        }
    }
}
