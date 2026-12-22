using System;
using System.Collections;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;

namespace OpenHood.Compat
{
    // One line for each Sim in the world and game hour, for a developer who
    // asks why Sims stand around. It reads fields of the game's objects
    // between two frames and calls none of its methods.
    internal sealed class LiveSims
    {
        internal const string Variable = "OPENHOOD_LIVE_SIMS";
        private const int MaxSims = 500;
        private const int MaxFailures = 5;
        private const BindingFlags Any = BindingFlags.Instance | BindingFlags.Static
            | BindingFlags.Public | BindingFlags.NonPublic;
        private static readonly string[] motiveNames =
            { "Hunger", "Energy", "Bladder", "Hygiene", "Social", "Fun" };

        internal delegate int Progress(ulong guid, float[] values, out ulong carrier);

        private readonly long hourTicks;
        private readonly Progress progress;
        private readonly Action<string> log;
        private readonly FieldInfo actors, activeLot, lotId, proxy, objectId, guid;
        private readonly FieldInfo description, firstName, lastName, household, homeLot, lotCurrent, posture, asleep;
        private readonly FieldInfo queue, interactions, headActive, running, startedAt, ticks, pair, target;
        private readonly FieldInfo components, routeActions, autonomy, detailed, updated;
        private readonly FieldInfo motives, motiveTable, motiveValue, motiveDecays;
        private readonly FieldInfo situations, situationList, leader, members, memberKeys, groupCheck, alarm;
        private readonly FieldInfo metaAllowed, metaDisabled, inTurn, emptySince;
        private readonly FieldInfo lastWorked, lastOwnChoice, exitReason, hidden, mood, moodValue;
        private readonly FieldInfo service, role, careers, job, venue;
        private readonly Type grouping;
        private readonly Type routing;
        private readonly int[] motiveKeys;
        private readonly System.Collections.Generic.Dictionary<Type, string> kindNames =
            new System.Collections.Generic.Dictionary<Type, string>();
        private readonly System.Collections.Generic.Dictionary<ulong, float> refusedBefore =
            new System.Collections.Generic.Dictionary<ulong, float>();
        private readonly System.Collections.Generic.Dictionary<ulong, Past> pasts =
            new System.Collections.Generic.Dictionary<ulong, Past>();
        private long next, nextLook;
        private int failures;
        private bool stopped;

        internal LiveSims(Assembly gameplay, long hourTicks, Progress progress, Action<string> log)
        {
            if (hourTicks < 1)
                throw new ArgumentOutOfRangeException("hourTicks");
            this.hourTicks = hourTicks;
            this.progress = progress;
            this.log = log;
            const string game = "Sims3.Gameplay.";
            Type manager = gameplay.GetType(game + "Core.LotManager", true);
            actors = Field(manager, "sActorList");
            activeLot = Field(manager, "sActiveLot");
            Type lot = gameplay.GetType(game + "Core.Lot", true);
            lotId = Field(lot, "mLotId");
            venue = Field(lot, "mMetaAutonomyType");
            Type sim = gameplay.GetType(game + "Actors.Sim", true);
            proxy = Field(sim, "mParent");
            description = Field(sim, "mSimDescription");
            firstName = Field(description.FieldType, "mFirstName");
            lastName = Field(description.FieldType, "mLastName");
            household = Field(description.FieldType, "mHousehold");
            homeLot = Field(household.FieldType, "mLotId");
            lotCurrent = Field(sim, "mLotCurrent");
            posture = Field(sim, "mPosture");
            asleep = Field(sim, "mIsSleeping");
            queue = Field(sim, "mInteractionQueue");
            interactions = Field(queue.FieldType, "mInteractionList");
            headActive = Field(queue.FieldType, "mIsHeadInteractionActive");
            running = Field(queue.FieldType, "mRunningInteractions");
            Type interaction = gameplay.GetType(game + "Interactions.InteractionInstance", true);
            startedAt = Field(interaction, "InteractionStartedAt");
            ticks = Field(startedAt.FieldType, "Ticks");
            pair = Field(interaction, "InteractionObjectPair");
            target = Field(pair.FieldType, "mTarget");
            components = Field(sim, "mObjComponents");
            routing = gameplay.GetType(game + "ObjectComponents.RoutingComponent", true);
            routeActions = Field(routing, "mRouteActions");
            autonomy = Field(sim, "mAutonomy");
            detailed = Field(autonomy.FieldType, "mbHighLOD");
            updated = Field(autonomy.FieldType, "mLastTime");
            motives = Field(autonomy.FieldType, "mMotives");
            motiveTable = Field(motives.FieldType, "mMotives");
            Type motive = gameplay.GetType(game + "Autonomy.Motive", true);
            motiveValue = Field(motive, "mValue");
            motiveDecays = Field(motive, "mInstanceHasDecay");
            situations = Field(autonomy.FieldType, "mSituationComponent");
            situationList = Field(situations.FieldType, "mSituations");
            grouping = gameplay.GetType(game + "Situations.GroupingSituation", true);
            leader = Field(grouping, "mLeader");
            members = Field(grouping, "mParticipants");
            memberKeys = Field(members.FieldType, "mKeys");
            groupCheck = Field(grouping, "mValidationAlarmHandle");
            alarm = Field(groupCheck.FieldType, "mId");
            metaAllowed = Field(autonomy.FieldType, "AllowedToRunMetaAutonomy");
            metaDisabled = Field(autonomy.FieldType, "mAutonomyDisabledCount");
            inTurn = Field(autonomy.FieldType, "InAutonomyManagerQueue");
            emptySince = Field(autonomy.FieldType, "mTimeInteractionQueueBecameEmpty");
            lastWorked = Field(sim, "mLastInteractionSucceeded");
            lastOwnChoice = Field(sim, "mLastInteractionWasAutonomous");
            exitReason = Field(sim, "mExitReason");
            hidden = Field(sim, "WasHiddenForLowAutonomy");
            mood = Field(sim, "mMoodManager");
            moodValue = Field(mood.FieldType, "mMoodValue");
            service = Field(description.FieldType, "Service");
            role = Field(description.FieldType, "AssignedRole");
            careers = Field(description.FieldType, "CareerManager");
            job = Field(careers.FieldType, "mJob");
            Type kinds = gameplay.GetType(game + "Autonomy.CommodityKind", true);
            motiveKeys = Array.ConvertAll(motiveNames, name => Convert.ToInt32(Enum.Parse(kinds, name)));
            Type script = Type.GetType("ScriptCore.ScriptProxy, ScriptCore", false)
                ?? gameplay.GetType("ScriptCore.ScriptProxy", true);
            objectId = Field(script, "mObjectId");
            guid = Field(objectId.FieldType, "mValue");
        }

        // Null unless the variable asks for the trace. A game this code does
        // not know leaves one line and no trace.
        internal static LiveSims Create(Assembly gameplay, long hourTicks, Action<string> log)
        {
            string value = Environment.GetEnvironmentVariable(Variable);
            if (string.IsNullOrEmpty(value) || value == "0")
                return null;
            if (value != "1")
            {
                log(Variable + "=\"" + value + "\" is ignored: expected 1");
                return null;
            }
            try
            {
                return new LiveSims(gameplay, hourTicks, Read, log);
            }
            catch (Exception error)
            {
                log("SIM_HOUR_FAIL " + Line(error));
                return null;
            }
        }

        // Called between frames on the driver thread, with the ticks of this
        // session and the game's own clock.
        internal void Observe(long elapsed, long clock)
        {
            if (stopped)
                return;
            if (elapsed >= nextLook)
            {
                nextLook = elapsed + Math.Max(1, hourTicks / 60);
                Look(clock);
            }
            if (elapsed < next)
                return;
            next = checked((elapsed / hourTicks + 1) * hourTicks);
            var watch = Stopwatch.StartNew();
            try
            {
                var sims = (IList)actors.GetValue(null);
                object active = activeLot.GetValue(null);
                int count = sims == null ? 0 : sims.Count, failed = 0;
                for (int i = 0; i < count && i < MaxSims; ++i)
                {
                    object sim = sims[i];
                    if (sim == null)
                        continue;
                    string line;
                    try
                    {
                        line = Describe(sim, active, elapsed, clock);
                    }
                    catch (Exception error)
                    {
                        // One odd Sim must not silence the others.
                        ++failed;
                        if (++failures > MaxFailures)
                            continue;
                        line = "SIM_HOUR_FAIL tick=" + Number(elapsed) + " entry=" + Number(i) + " " + Line(error);
                    }
                    log(line);
                }
                log("SIM_HOUR_END tick=" + Number(elapsed) + " hour=" + Short((float)(clock % (24 * hourTicks)) / hourTicks) + " sims=" + Number(count)
                    + " cut=" + Number(Math.Max(0, count - MaxSims)) + " failed=" + Number(failed) + " ms="
                    + watch.Elapsed.TotalMilliseconds.ToString("0.0", CultureInfo.InvariantCulture));
            }
            catch (Exception error)
            {
                stopped = true;
                log("SIM_HOUR_FAIL tick=" + Number(elapsed) + " " + Line(error));
            }
        }

        private string Describe(object sim, object active, long elapsed, long clock)
        {
            ulong id = Id(sim);
            object about = description.GetValue(sim);
            object lot = lotCurrent.GetValue(sim);
            var line = new StringBuilder("SIM_HOUR tick=").Append(Number(elapsed))
                .Append(" sim=").Append(id.ToString("X16"))
                .Append(" name=\"").Append(about == null ? string.Empty : Name(about)).Append('"')
                .Append(" lot=").Append(lot == null ? "none" : ((ulong)lotId.GetValue(lot)).ToString("X16"))
                .Append(" home=").Append(Home(about, lot))
                .Append(" active=").Append(lot != null && ReferenceEquals(lot, active) ? 1 : 0);

            var values = new float[9];
            ulong carrier = 0;
            int follows = id == 0 ? -1 : progress(id, values, out carrier);
            line.Append(" pos=").Append(follows < 0 || float.IsNaN(values[0]) ? "none"
                : Short(values[0]) + "," + Short(values[1]) + "," + Short(values[2]));
            line.Append(" refused=").Append(follows < 0 ? "none" : Short(Refused(id, values[4])));

            object plans = queue.GetValue(sim);
            var entries = plans == null ? null : (IList)interactions.GetValue(plans);
            object head = entries == null || entries.Count == 0 ? null : entries[0];
            object current = head != null && (bool)headActive.GetValue(plans) ? head : null;
            line.Append(" interaction=").Append(TypeName(current));
            if (current != null)
            {
                // Zero until the interaction has begun.
                long since = (long)ticks.GetValue(startedAt.GetValue(current));
                line.Append(" for=").Append(since <= 0 ? "none" : Number(clock - since))
                    .Append(" target=").Append(Target(current)).Append(" kind=").Append(Kind(current.GetType()));
            }
            // A change of posture runs before the head of the queue is active.
            object inner = plans == null ? null : Top(running.GetValue(plans));
            if (inner != null && !ReferenceEquals(inner, current))
            {
                long since = (long)ticks.GetValue(startedAt.GetValue(inner));
                line.Append(" inner=").Append(TypeName(inner))
                    .Append(" innerfor=").Append(since <= 0 ? "none" : Number(clock - since));
            }
            line.Append(" posture=").Append(TypeName(posture.GetValue(sim)))
                .Append(" asleep=").Append((bool)asleep.GetValue(sim) ? 1 : 0)
                .Append(" queue=").Append(Number(entries == null ? 0 : entries.Count))
                .Append(" head=").Append(TypeName(head));

            int steps = Steps(sim);
            line.Append(" route=").Append(follows == 1 ? "running" : steps > 0 ? "waiting" : "none");
            if (follows == 1)
                line.Append(" walked=").Append(Short(values[3]));
            if (carrier != 0)
                line.Append(" carrier=").Append(carrier.ToString("X16"))
                    .Append(" carrierroute=").Append(follows == 2 ? "running" : "none");
            if (follows == 2)
                line.Append(" walked=").Append(Short(values[3]));
            AppendMotives(line, sim, clock);
            AppendReasons(line, id, sim, about, lot, clock);
            line.Append(" opacity=").Append(Known(follows, values[5]))
                .Append(" shown=").Append(Known(follows, values[6]))
                .Append(" room=").Append(Known(follows, values[7]))
                .Append(" outside=").Append(Known(follows, values[8]));
            return line.ToString();
        }

        private static string Known(int follows, float value)
        {
            // One step of opacity is 0.004.
            return follows < 0 || float.IsNaN(value) ? "none" : value.ToString("0.###", CultureInfo.InvariantCulture);
        }

        private void AppendMotives(StringBuilder line, object sim, long clock)
        {
            object mind = autonomy.GetValue(sim);
            // Without detail only a run of autonomy updates the motives.
            line.Append(" lod=").Append(mind == null ? "none" : (bool)detailed.GetValue(mind) ? "high" : "low");
            float minutes = mind == null ? 0 : (float)updated.GetValue(mind);
            line.Append(" updated=").Append(minutes == 0 ? "none"
                : Number(Math.Max(0, clock - (long)(minutes * (double)hourTicks / 60))));
            string held = string.Empty;
            object set = mind == null ? null : motives.GetValue(mind);
            var table = set == null ? null : (IDictionary)motiveTable.GetValue(set);
            for (int i = 0; i < motiveNames.Length; ++i)
            {
                object motive = table == null ? null : table[motiveKeys[i]];
                line.Append(' ').Append(motiveNames[i].ToLowerInvariant()).Append('=')
                    .Append(motive == null ? "none" : Short((float)motiveValue.GetValue(motive)));
                if (motive != null && !(bool)motiveDecays.GetValue(motive))
                    held += (held.Length == 0 ? "" : "|") + motiveNames[i].ToLowerInvariant();
            }
            // Some venues hold needs of visitors in place.
            line.Append(" held=").Append(held.Length == 0 ? "none" : held);
        }

        // What keeps a Sim from choosing something: who it is with, whether the
        // town wide choice is open to it, what it did last and how that ended.
        private void AppendReasons(StringBuilder line, ulong id, object sim, object about, object lot, long clock)
        {
            object mind = autonomy.GetValue(sim);
            line.Append(" venue=").Append(lot == null ? "none" : venue.GetValue(lot).ToString())
                .Append(" with=");
            object holder = mind == null ? null : situations.GetValue(mind);
            var list = holder == null ? null : (IList)situationList.GetValue(holder);
            int named = 0;
            if (list != null)
                foreach (object situation in list)
                    if (situation != null)
                    {
                        line.Append(named++ == 0 ? "" : "|").Append(TypeName(situation));
                        if (grouping.IsInstanceOfType(situation))
                            AppendGroup(line, situation);
                    }
            if (named == 0)
                line.Append("none");
            if (mind != null)
            {
                long since = (long)ticks.GetValue(emptySince.GetValue(mind));
                line.Append(" meta=").Append((bool)metaAllowed.GetValue(mind) ? 1 : 0)
                    .Append(" disabled=").Append(Number((int)metaDisabled.GetValue(mind)))
                    .Append(" inturn=").Append((bool)inTurn.GetValue(mind) ? 1 : 0)
                    .Append(" emptyfor=").Append(since <= 0 ? "none" : Number(clock - since));
            }
            Past past;
            if (!pasts.TryGetValue(id, out past))
                past = new Past();
            line.Append(" last=").Append(past.Name).Append(" lastseen=")
                .Append(past.Name == "none" ? "none" : Number(clock - past.Seen))
                .Append(" begun=").Append(Number(past.Begun))
                .Append(" lastok=").Append((bool)lastWorked.GetValue(sim) ? 1 : 0)
                .Append(" lastauto=").Append((bool)lastOwnChoice.GetValue(sim) ? 1 : 0)
                .Append(" exit=").Append(exitReason.GetValue(sim).ToString().Replace(", ", "|"));
            past.Begun = 0;
            object feeling = mood.GetValue(sim);
            line.Append(" mood=").Append(feeling == null ? "none" : Number((int)moodValue.GetValue(feeling)));
            object career = about == null ? null : careers.GetValue(about);
            line.Append(" job=").Append(TypeName(career == null ? null : job.GetValue(career)))
                .Append(" role=").Append(TypeName(about == null ? null : role.GetValue(about)))
                .Append(" service=").Append(TypeName(about == null ? null : service.GetValue(about)))
                .Append(" hidden=").Append((bool)hidden.GetValue(sim) ? 1 : 0);
        }

        // The game checks a group every quarter of an hour by an alarm,
        // and only that check ends it for tired or unhappy members.
        private void AppendGroup(StringBuilder line, object group)
        {
            object first = leader.GetValue(group);
            object table = members.GetValue(group);
            var keys = table == null ? null : (ICollection)memberKeys.GetValue(table);
            uint check = (uint)alarm.GetValue(groupCheck.GetValue(group));
            line.Append("(leader=").Append(first == null ? "none" : Id(first).ToString("X16"))
                .Append(",members=").Append(Number(keys == null ? 0 : keys.Count))
                .Append(",check=").Append(check == 0 ? 0 : 1).Append(')');
        }

        // The game forgets which interaction ended, so the trace looks once a
        // game minute. One that begins and ends between two looks is missed.
        private void Look(long clock)
        {
            try
            {
                var sims = (IList)actors.GetValue(null);
                for (int i = 0; sims != null && i < sims.Count && i < MaxSims; ++i)
                {
                    object plans = sims[i] == null ? null : queue.GetValue(sims[i]);
                    if (plans == null || !(bool)headActive.GetValue(plans))
                        continue;
                    var entries = (IList)interactions.GetValue(plans);
                    if (entries == null || entries.Count == 0 || entries[0] == null)
                        continue;
                    ulong id = Id(sims[i]);
                    Past past;
                    if (!pasts.TryGetValue(id, out past))
                        pasts.Add(id, past = new Past());
                    string name = TypeName(entries[0]);
                    long started = (long)ticks.GetValue(startedAt.GetValue(entries[0]));
                    if (name != past.Name || started != past.Started)
                        ++past.Begun;
                    past.Name = name;
                    past.Started = started;
                    past.Seen = clock;
                }
            }
            catch (Exception error)
            {
                nextLook = long.MaxValue;
                log("SIM_HOUR_FAIL look " + Line(error));
            }
        }

        private sealed class Past
        {
            internal string Name = "none";
            internal long Started, Seen;
            internal int Begun;
        }

        // The steps the script still has on its route, the current one included.
        private int Steps(object sim)
        {
            var list = (IList)components.GetValue(sim);
            if (list != null)
                foreach (object component in list)
                    if (routing.IsInstanceOfType(component))
                    {
                        var steps = (ICollection)routeActions.GetValue(component);
                        return steps == null ? 0 : steps.Count;
                    }
            return 0;
        }

        private ulong Id(object sim)
        {
            object script = proxy.GetValue(sim);
            return script == null || !objectId.DeclaringType.IsInstanceOfType(script)
                ? 0 : (ulong)guid.GetValue(objectId.GetValue(script));
        }

        // At low detail a Sim that stands at home is at rest; one that stands
        // elsewhere with refused plans is locked in.
        private string Home(object about, object lot)
        {
            object family = about == null ? null : household.GetValue(about);
            ulong home = family == null ? 0 : (ulong)homeLot.GetValue(family);
            return home == 0 || lot == null ? "none" : home == (ulong)lotId.GetValue(lot) ? "1" : "0";
        }

        // Plans without a route since the last line of this Sim. A count that
        // fell belongs to a world loaded since then.
        private float Refused(ulong id, float total)
        {
            float before;
            refusedBefore.TryGetValue(id, out before);
            refusedBefore[id] = total;
            return total < before ? total : total - before;
        }

        private string Name(object about)
        {
            return (firstName.GetValue(about) + " " + lastName.GetValue(about)).Trim().Replace('"', '\'')
                .Replace("\r", " ").Replace("\n", " ");
        }

        private string Target(object interaction)
        {
            object about = pair.GetValue(interaction);
            return TypeName(about == null ? null : target.GetValue(about));
        }

        // Work and school keep a Sim in one place for hours by design.
        private string Kind(Type type)
        {
            string kind;
            if (kindNames.TryGetValue(type, out kind))
                return kind;
            kind = "other";
            for (Type at = type; at != null; at = at.BaseType)
                if (at.Name.StartsWith("RabbitHoleInteraction", StringComparison.Ordinal))
                    kind = "rabbithole";
            foreach (Type part in type.GetInterfaces())
                if (part.Name == "ICountsAsWorking")
                    kind = "work";
            kindNames.Add(type, kind);
            return kind;
        }

        private static object Top(object stack)
        {
            // The enumerator of a stack begins with the newest entry.
            foreach (object entry in (IEnumerable)stack ?? new object[0])
                return entry;
            return null;
        }

        private static string TypeName(object value)
        {
            if (value == null)
                return "none";
            // A generic type lists its arguments in brackets, with their assemblies.
            string name = value.GetType().FullName;
            int arguments = name.IndexOf('[');
            return (arguments < 0 ? name : name.Substring(0, arguments)).Replace("Sims3.Gameplay.", "");
        }

        private static string Short(float value)
        {
            return value.ToString("0.#", CultureInfo.InvariantCulture);
        }

        private static string Number(long value)
        {
            return value.ToString(CultureInfo.InvariantCulture);
        }

        private static string Line(Exception error)
        {
            Exception cause = error.GetBaseException();
            return cause.GetType().Name + ": " + cause.Message.Replace("\r", "").Replace("\n", " | ");
        }

        private static FieldInfo Field(Type type, string name)
        {
            for (Type at = type; at != null; at = at.BaseType)
            {
                var field = at.GetField(name, Any | BindingFlags.DeclaredOnly);
                if (field != null)
                    return field;
            }
            throw new MissingFieldException(type.FullName, name);
        }

        private static int Read(ulong guid, float[] values, out ulong carrier)
        {
            return ReadNative(guid, values, out carrier);
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_sim_hour_v2", ExactSpelling = true)]
        private static extern int ReadNative(ulong guid, [Out, MarshalAs(UnmanagedType.LPArray, SizeConst = 9)] float[] values,
            out ulong carrier);
    }
}
