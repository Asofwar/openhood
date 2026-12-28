using System;
using System.Collections.Generic;
using System.Threading;

namespace OpenHood.Compat
{
    // Tracks the startup-object latch of the native script host. Reading its
    // signed state alone does not establish that every native input was observed.
    internal sealed class WorldReadyBarrier
    {
        private readonly HashSet<ulong> counted = new HashSet<ulong>();
        private int pending;
        private bool blocked;
        private bool signalQueued;
        private bool retired;
        private bool deferredCatalogCovered;

        internal int Pending
        {
            get { lock (counted) return pending; }
        }

        internal void Block()
        {
            lock (counted)
            {
                if (retired)
                    return;
                counted.Clear();
                blocked = true;
                pending = 0;
                signalQueued = false;
                deferredCatalogCovered = false;
            }
        }

        internal void Unblock()
        {
            lock (counted)
            {
                if (retired)
                    return;
                blocked = false;
                QueueSignalIfReady();
            }
        }

        internal void AddSaved(ulong guid)
        {
            lock (counted)
                Add(guid);
        }

        internal void ObserveDeferredCatalogChanges(int outstanding)
        {
            lock (counted)
            {
                if (blocked && !retired)
                    deferredCatalogCovered = outstanding == 0;
            }
        }

        internal void AddCreated(ulong guid, bool deferred)
        {
            lock (counted)
            {
                if (deferred && blocked)
                    Add(guid);
            }
        }

        private void Add(ulong guid)
        {
            if (!retired && pending >= 0 && counted.Add(guid))
                pending = unchecked(pending + 1);
        }

        internal void CompletePublished(IEnumerable<ulong> ids)
        {
            lock (counted)
            {
                int completed = 0;
                foreach (ulong id in ids)
                    if (counted.Remove(id))
                        ++completed;
                Complete(completed);
            }
        }

        internal void Remove(ulong guid)
        {
            lock (counted)
            {
                if (counted.Remove(guid))
                    Complete(1);
            }
        }

        private void Complete(int count)
        {
            if (retired || count == 0)
                return;
            if (pending > 0)
                pending = unchecked(pending - count);
            QueueSignalIfReady();
        }

        private void QueueSignalIfReady()
        {
            if (!blocked && pending == 0)
            {
                pending = -1;
                signalQueued = true;
            }
        }

        internal bool TryTakeSignal(bool finishedSaveEventDelivered, bool allNativeSourcesObserved)
        {
            lock (counted)
            {
                if (retired || !finishedSaveEventDelivered || !allNativeSourcesObserved
                    || !deferredCatalogCovered || !signalQueued)
                    return false;
                signalQueued = false;
                return true;
            }
        }

        internal bool CanDeliver(bool allNativeSourcesObserved)
        {
            lock (counted)
                return !retired && allNativeSourcesObserved && deferredCatalogCovered && signalQueued;
        }

        internal void Rollback()
        {
            lock (counted)
            {
                counted.Clear();
                signalQueued = false;
                retired = true;
                pending = 0;
            }
        }
    }

    internal sealed class SavedWorldActivation
    {
        private int notificationsStarted;
        private bool scenePending;
        private bool active;

        internal bool ScenePending { get { return Volatile.Read(ref scenePending); } }

        internal bool Notify(WorldReadyBarrier barrier, long payload, bool producerRegistered,
            Action<uint> finishSave, Action finishWorld)
        {
            bool sourcesObserved = payload >= 0 && payload <= uint.MaxValue;
            if (!producerRegistered || !barrier.CanDeliver(sourcesObserved)
                || Interlocked.CompareExchange(ref notificationsStarted, 1, 0) != 0)
                return false;
            finishSave((uint)payload);
            if (!barrier.TryTakeSignal(true, sourcesObserved))
                throw new InvalidOperationException("The saved world readiness signal is no longer available.");
            finishWorld();
            Volatile.Write(ref scenePending, true);
            return true;
        }

        internal bool ConfirmLive(bool originalLiveState, object expectedHousehold, object activeHousehold)
        {
            if (!ScenePending || !originalLiveState || active)
                return false;
            if (expectedHousehold == null || !ReferenceEquals(expectedHousehold, activeHousehold))
                throw new InvalidOperationException("The original live state selected a different saved household.");
            active = true;
            Volatile.Write(ref scenePending, false);
            return true;
        }

        /// A new game, or a save that no home is played in, has started once the scripts show one of their own screens.
        internal bool ConfirmWithoutHousehold(bool originalState)
        {
            if (!ScenePending || !originalState || active)
                return false;
            active = true;
            Volatile.Write(ref scenePending, false);
            return true;
        }
    }
}
