//! The simulator's object hash tables and their iteration order.
//!
//! The simulator indexes script objects by 64-bit GUID in EASTL `hash_map`s.
//! The low 32 bits modulo the bucket count select the bucket. Each insertion
//! adds a node at the front. Before allocating that node, the table checks
//! whether the new size exceeds its resize threshold. The load factor is 1.0
//! and the growth factor is 2.0. Rehashing visits each old chain front first
//! and places each node at the front of its new bucket. Erase and clear keep
//! the buckets and threshold. Iteration visits buckets in ascending order
//! and starts at the front of each chain.
//!
//! Published objects occupy one table (`+0x1660`). Objects created since the
//! last `PendingAdds` occupy another (`+0x1680`). `Query_GetObjects` visits
//! them in that order and skips GUIDs queued for removal (`+0xC04`).

use oh_scripthost::scheduler::{CreatedWorker, Execution};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

/// The table starts with one static bucket and grows to two on first use.
/// After that, each growth selects the first listed prime at least twice
/// the current bucket count. This always leaves room for the next insertion.
const BUCKET_COUNTS: [usize; 27] = [
    1, 2, 5, 11, 23, 47, 97, 199, 409, 823, 1741, 3739, 7517, 15173, 30727, 62233, 126271, 256279,
    520241, 1056323, 2144977, 4355707, 8844859, 17961079, 36473443, 74066549, 150406843,
];

/// One EASTL `hash_map` keyed by GUID. Each chain is stored back to front,
/// so the front of a bucket is the last element of its vector.
#[derive(Clone, Debug)]
pub(crate) struct ObjectTable {
    buckets: Vec<Vec<u64>>,
    size: usize,
    /// The policy's `mnNextResize` (`+0x18` of the table), 0 when fresh.
    next_resize: usize,
}

impl Default for ObjectTable {
    fn default() -> Self {
        Self {
            buckets: vec![Vec::new(); BUCKET_COUNTS[0]],
            size: 0,
            next_resize: 0,
        }
    }
}

impl ObjectTable {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.size
    }

    #[cfg(test)]
    pub(crate) fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    pub(crate) fn contains(&self, guid: u64) -> bool {
        self.buckets[bucket(guid, self.buckets.len())].contains(&guid)
    }

    /// Inserts a new key at the front of its bucket; an existing key keeps its
    /// node. Returns `None` when the table would outgrow the known primes.
    pub(crate) fn insert(&mut self, guid: u64) -> Option<bool> {
        if self.contains(guid) {
            return Some(false);
        }
        if let Some(count) = self.growth()? {
            let mut grown: Vec<Vec<u64>> = vec![Vec::new(); count];
            for chain in &self.buckets {
                for &moved in chain.iter().rev() {
                    grown[bucket(moved, count)].push(moved);
                }
            }
            self.buckets = grown;
        }
        let count = self.buckets.len();
        self.buckets[bucket(guid, count)].push(guid);
        self.size += 1;
        Some(true)
    }

    /// Checks whether inserting one more element requires a larger bucket array.
    fn growth(&mut self) -> Option<Option<usize>> {
        let wanted = self.size + 1;
        if wanted <= self.next_resize {
            return Some(None);
        }
        let current = match self.buckets.len() {
            1 => 0,
            count => count,
        };
        if wanted <= current {
            self.next_resize = current;
            return Some(None);
        }
        let request = wanted.max(current * 2);
        let count = *BUCKET_COUNTS[1..].iter().find(|&&count| count >= request)?;
        // Only twice a reached count can be requested, so the first listed
        // count above it is also the first prime above it.
        if request != current * 2 && current != 0 {
            return None;
        }
        self.next_resize = count;
        Some(Some(count))
    }

    /// Erases a key; the other nodes keep their order.
    pub(crate) fn erase(&mut self, guid: u64) -> bool {
        let count = self.buckets.len();
        let chain = &mut self.buckets[bucket(guid, count)];
        let Some(position) = chain.iter().position(|&key| key == guid) else {
            return false;
        };
        chain.remove(position);
        self.size -= 1;
        true
    }

    /// Erases every node, keeping the buckets and the resize threshold.
    pub(crate) fn clear(&mut self) {
        self.buckets.iter_mut().for_each(Vec::clear);
        self.size = 0;
    }

    /// Walks the buckets in ascending order, each from its front.
    pub(crate) fn iter(&self) -> impl Iterator<Item = u64> + '_ {
        self.buckets
            .iter()
            .flat_map(|chain| chain.iter().rev().copied())
    }
}

fn bucket(guid: u64, count: usize) -> usize {
    (guid as u32 as usize) % count
}

/// The order a fresh table returns after inserting distinct GUIDs in order.
#[cfg(test)]
pub(crate) fn iteration_order(inserted: &[u64]) -> Option<Vec<u64>> {
    let mut table = ObjectTable::default();
    for &guid in inserted {
        table.insert(guid)?;
    }
    Some(table.iter().collect())
}

/// The published (`+0x1660`) and pending (`+0x1680`) tables of the saved
/// world's simulator from its first `PendingAdds` on, with the removal
/// list (`+0xBFC`).
#[derive(Debug, Default)]
pub(crate) struct SimulatorTables {
    // Standalone tasks may already be running before a world is installed.
    reader: Option<u32>,
    published: ObjectTable,
    pending: ObjectTable,
    standalone: BTreeSet<u64>,
    removals: Vec<u64>,
    initial: Vec<u64>,
    execution: [ObjectTable; 3],
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PublicationError {
    MissingWorkerObject,
    DuplicateTask,
    TableFull,
}

impl SimulatorTables {
    /// The tables after the loading `PendingAdds` moved `moved`, in that
    /// order, from the pending table into the empty published table. The
    /// pending table held those objects, so it keeps the buckets it grew to.
    pub(crate) fn after_pending_adds(reader: u32, moved: &[u64]) -> Option<Self> {
        let mut published = ObjectTable::default();
        let mut pending = ObjectTable::default();
        for &guid in moved {
            if !published.insert(guid)? || !pending.insert(guid)? {
                return None;
            }
        }
        pending.clear();
        Some(Self {
            reader: Some(reader),
            published,
            pending,
            initial: moved.to_vec(),
            ..Self::default()
        })
    }

    /// Immediate creation with flag 1 adds the script object only to the pending table.
    pub(crate) fn add_created(&mut self, guid: u64) -> Option<()> {
        if self.standalone.contains(&guid) {
            return None;
        }
        self.pending.insert(guid).map(drop)
    }

    /// Record AddObject at the call site so collisions with catalog objects
    /// follow the actual insertion order in the shared pending table.
    fn add_standalone(&mut self, id: u64) -> Result<(), PublicationError> {
        if self.contains(id) {
            return Err(PublicationError::DuplicateTask);
        }
        self.pending.insert(id).ok_or(PublicationError::TableFull)?;
        self.standalone.insert(id);
        Ok(())
    }

    /// Queues a GUID from either table for removal, preserving duplicate requests.
    pub(crate) fn destroy(&mut self, guid: u64) {
        if self.published.contains(guid) || self.pending.contains(guid) {
            self.removals.push(guid);
        }
    }

    /// Preserve the initial publication order and append later creations in
    /// pending bucket order. Queued removals are erased from both tables.
    fn step(&mut self) -> Option<Vec<u64>> {
        let mut moved = std::mem::take(&mut self.initial);
        if self.pending.size > 0 {
            for guid in self.pending.iter() {
                // ITask has a managed proxy but no world object for Queries.
                if !self.standalone.contains(&guid) {
                    self.published.insert(guid)?;
                }
                moved.push(guid);
            }
            self.pending.clear();
            self.standalone.clear();
        }
        for guid in std::mem::take(&mut self.removals) {
            self.pending.erase(guid);
            self.published.erase(guid);
        }
        Some(moved)
    }

    /// Each execution mode owns a separate hash table. Keep the buckets
    /// between steps, including a published worker waiting for its phase.
    fn publish_created(
        &mut self,
        workers: &BTreeMap<u64, CreatedWorker>,
    ) -> Result<Vec<u64>, PublicationError> {
        // Check the complete batch before moving any objects. A cancelled
        // creation must not consume another worker's first publication.
        let mut additions = Vec::new();
        for (&id, worker) in workers {
            if let Some(sequence) = worker.standalone_order {
                if self.contains(id) {
                    return Err(PublicationError::DuplicateTask);
                }
                // An installed world can replace the startup tables between
                // registration and publication. Carry live Task entries over.
                if !self.standalone.contains(&id)
                    && (!worker.published || !self.execution[2].contains(id))
                {
                    additions.push((sequence, id));
                }
                continue;
            }
            let present = if worker.published {
                self.published.contains(id) && self.execution.iter().any(|table| table.contains(id))
            } else {
                self.pending.contains(id)
                    || (!self.initial.is_empty() && self.published.contains(id))
            };
            if !present || self.removed(id) {
                return Err(PublicationError::MissingWorkerObject);
            }
        }
        additions.sort_unstable();
        for (_, id) in additions {
            self.add_standalone(id)?;
        }
        let moved = self.step().ok_or(PublicationError::TableFull)?;
        if workers.is_empty() {
            for table in &mut self.execution {
                if table.size != 0 {
                    table.clear();
                }
            }
            return Ok(Vec::new());
        }
        for table in &mut self.execution {
            if table.size == 0 {
                continue;
            }
            let stale: Vec<_> = table
                .iter()
                .filter(|id| {
                    !workers.get(id).is_some_and(|w| {
                        w.published
                            && (w.standalone_order.is_some() || self.published.contains(*id))
                    })
                })
                .collect();
            for id in stale {
                table.erase(id);
            }
        }
        for id in moved {
            let Some(worker) = workers.get(&id) else {
                continue;
            };
            if worker.standalone_order.is_none()
                && (!self.published.contains(id) || worker.published)
            {
                continue;
            }
            let index = match worker.execution {
                Execution::OneShot => 0,
                Execution::Threaded => 1,
                Execution::Task => 2,
            };
            self.execution[index]
                .insert(id)
                .ok_or(PublicationError::TableFull)?;
        }
        Ok(self.execution.iter().flat_map(ObjectTable::iter).collect())
    }

    fn removed(&self, guid: u64) -> bool {
        self.removals.contains(&guid)
    }

    /// Resolve one roster entry without allocating a snapshot of the world.
    /// Array queries also see pending additions, while counts only use published objects.
    pub(crate) fn queryable(&self, guid: u64, include_pending: bool) -> bool {
        (self.published.contains(guid)
            || (include_pending && self.pending.contains(guid) && !self.standalone.contains(&guid)))
            && !self.removed(guid)
    }

    /// The candidates of `Query_GetObjects`: published, then pending objects.
    pub(crate) fn all_objects(&self) -> Vec<u64> {
        self.published
            .iter()
            .chain(self.pending.iter())
            .filter(|&guid| !self.standalone.contains(&guid) && !self.removed(guid))
            .collect()
    }

    /// `Query_CountObjects` counts published objects only, excluding queued removals.
    pub(crate) fn published_objects(&self) -> Vec<u64> {
        self.published
            .iter()
            .filter(|&guid| !self.removed(guid))
            .collect()
    }

    pub(crate) fn contains(&self, guid: u64) -> bool {
        self.published.contains(guid)
            || (self.pending.contains(guid) && !self.standalone.contains(&guid))
    }
}

/// The tables of the active saved world. This lock is a leaf: the scheduler
/// takes it while it holds its own lock, so no code may call the scheduler
/// or the reader registry while holding it.
static TABLES: Mutex<Option<SimulatorTables>> = Mutex::new(None);

/// A world proxy reserves its ID through the removal pass, even when queries skip it.
pub(super) fn contains_world_task(id: u64) -> bool {
    TABLES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|tables| tables.contains(id))
}

pub(super) fn add_standalone(id: u64) -> Result<(), PublicationError> {
    TABLES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(SimulatorTables::default)
        .add_standalone(id)
}

/// Applies `f` to the tables of `reader`, if they exist.
pub(crate) fn with<T>(reader: u32, f: impl FnOnce(&mut SimulatorTables) -> T) -> Option<T> {
    let mut tables = TABLES.lock().unwrap_or_else(PoisonError::into_inner);
    tables
        .as_mut()
        .filter(|tables| tables.reader == Some(reader))
        .map(f)
}

/// Installs the tables of a saved world after its loading `PendingAdds`.
pub(crate) fn install(tables: SimulatorTables) {
    *TABLES.lock().unwrap_or_else(PoisonError::into_inner) = Some(tables);
}

/// Drops the tables of a released reader.
pub(crate) fn release(reader: u32) {
    let mut tables = TABLES.lock().unwrap_or_else(PoisonError::into_inner);
    if tables
        .as_ref()
        .is_some_and(|tables| tables.reader == Some(reader))
    {
        *tables = None;
    }
}

/// Runs `PendingAdds` at the start of a simulator update or tick. If the
/// published table would outgrow the known primes, the tables are dropped
/// and the queries report their order as unknown.
pub(crate) fn step(workers: &BTreeMap<u64, CreatedWorker>) -> Option<Vec<u64>> {
    let mut tables = TABLES.lock().unwrap_or_else(PoisonError::into_inner);
    if tables.is_none() && workers.is_empty() {
        return Some(Vec::new());
    }
    let current = tables.get_or_insert_with(SimulatorTables::default);
    let result = current.publish_created(workers);
    if result == Err(PublicationError::TableFull) {
        *tables = None;
    }
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scripthost::{
        scheduler::{FirstPermit, ScheduleError},
        task_runtime::TaskRuntime,
    };

    #[test]
    fn standalone_registration_cannot_take_a_live_or_pending_world_id() {
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut tables = SimulatorTables::after_pending_adds(17, &[10, 11]).unwrap();
        tables.add_created(12).unwrap();
        tables.destroy(11);
        install(tables);
        assert!(contains_world_task(10));
        assert!(contains_world_task(11));
        assert!(contains_world_task(12));
        assert!(!contains_world_task(13));
        step(&BTreeMap::new()).unwrap();
        assert!(!contains_world_task(11));
        assert!(contains_world_task(12));
        release(17);
    }

    #[test]
    fn a_standalone_task_and_catalog_task_collide_in_both_tables() {
        let mut tables = SimulatorTables::after_pending_adds(1, &[]).unwrap();
        tables.add_standalone(3).unwrap();
        tables.add_created(1).unwrap();
        assert_eq!(
            tables.add_standalone(1),
            Err(PublicationError::DuplicateTask)
        );
        assert!(!tables.queryable(3, true));
        assert_eq!(tables.all_objects(), [1]);
        let task = |standalone_order| CreatedWorker {
            execution: Execution::Task,
            published: false,
            standalone_order,
        };
        let workers = BTreeMap::from([(1, task(None)), (3, task(Some(0)))]);
        assert_eq!(tables.publish_created(&workers).unwrap(), [3, 1]);
        assert_eq!(tables.published_objects(), [1]);
    }

    #[test]
    fn standalone_tasks_join_the_task_table_without_changing_world_queries() {
        let runtime = TaskRuntime::new(31);
        let mut tables = SimulatorTables::after_pending_adds(1, &[99]).unwrap();
        let first = runtime.register_worker(13, FirstPermit::NextPass).unwrap();
        let second = runtime.register_worker(2, FirstPermit::NextPass).unwrap();
        let physical = runtime
            .register_worker(11, FirstPermit::Created(Execution::Task))
            .unwrap();
        tables.add_created(11).unwrap();
        let retired = runtime.register_worker(8, FirstPermit::NextPass).unwrap();
        assert!(runtime.cancel(8).unwrap());
        assert!(retired.wait_for_start().unwrap().is_none());
        assert_eq!(runtime.dispatch(31).unwrap(), None);
        runtime.begin_pass().unwrap();
        runtime
            .publish_created(|w| tables.publish_created(w).ok())
            .unwrap();
        assert_eq!(runtime.dispatch(31).unwrap(), Some(11));
        physical
            .wait_for_start()
            .unwrap()
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(runtime.dispatch(31).unwrap(), Some(2));
        // A pass budget can expire before an already eligible task gets its turn.
        second.wait_for_start().unwrap().unwrap().finish().unwrap();
        runtime.begin_pass().unwrap();
        runtime
            .publish_created(|w| tables.publish_created(w).ok())
            .unwrap();
        assert_eq!(runtime.dispatch(31).unwrap(), Some(13));
        first.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.dispatch(31).unwrap(), None);
        assert_eq!(tables.all_objects(), [11, 99]);
    }

    #[test]
    fn a_lost_creation_does_not_consume_its_siblings_publication() {
        let runtime = TaskRuntime::new(3);
        let reserve = |id| {
            runtime
                .register_worker(id, FirstPermit::Created(Execution::Threaded))
                .unwrap()
        };
        let initial = reserve(7);
        let mut tables = SimulatorTables::after_pending_adds(1, &[9, 7]).unwrap();
        let missing = reserve(11);
        let live = reserve(15);
        tables.add_created(15).unwrap();
        assert_eq!(
            runtime.publish_created(|w| tables.publish_created(w).ok()),
            Err(ScheduleError::ObjectPublicationRejected.into())
        );
        assert_eq!(runtime.now().unwrap(), 3);
        assert_eq!(runtime.dispatch(3).unwrap(), None);
        assert!(runtime.cancel(11).unwrap());
        assert!(missing.wait_for_start().unwrap().is_none());
        runtime
            .publish_created(|w| tables.publish_created(w).ok())
            .unwrap();
        assert!(runtime.cancel(7).unwrap());
        assert!(initial.wait_for_start().unwrap().is_none());
        tables.destroy(7);
        let tick =
            runtime.dispatch_simulator(90, |w| tables.publish_created(w).ok(), |tick| tick == 4);
        assert_eq!(tick.unwrap(), Some(15));
        live.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.now().unwrap(), 4);
    }

    #[test]
    fn created_objects_enter_separate_execution_tables_in_pending_order() {
        let mut tables = SimulatorTables::after_pending_adds(1, &[11, 1, 6, 31]).unwrap();
        for id in [21, 16, 41, 12] {
            tables.add_created(id).unwrap();
        }
        let worker = |execution| CreatedWorker {
            execution,
            published: false,
            standalone_order: None,
        };
        let mut workers = BTreeMap::from([
            (11, worker(Execution::Threaded)),
            (1, worker(Execution::Threaded)),
            (21, worker(Execution::OneShot)),
            (16, worker(Execution::Task)),
            (41, worker(Execution::OneShot)),
        ]);
        // Insertion reverses collisions a second time in the execution tables.
        assert_eq!(
            tables.publish_created(&workers).unwrap(),
            [21, 41, 1, 11, 16]
        );
        workers.remove(&16);
        for worker in workers.values_mut() {
            worker.published = true;
        }
        assert_eq!(tables.publish_created(&workers).unwrap(), [21, 41, 1, 11]);
        workers.remove(&21);
        assert_eq!(tables.publish_created(&workers).unwrap(), [41, 1, 11]);
        tables.destroy(1);
        assert_eq!(
            tables.publish_created(&workers),
            Err(PublicationError::MissingWorkerObject)
        );
        workers.remove(&1);
        assert_eq!(tables.publish_created(&workers).unwrap(), [41, 11]);
    }

    #[test]
    fn buckets_ascend_and_later_keys_lead_their_bucket() {
        assert_eq!(iteration_order(&[4, 3]).unwrap(), [4, 3]);
        // The third insert grows the table to five buckets.
        assert_eq!(iteration_order(&[3, 4, 2]).unwrap(), [2, 3, 4]);
        // 1 and 3 share bucket 1 of two; the later one leads it.
        assert_eq!(iteration_order(&[1, 3]).unwrap(), [3, 1]);
    }

    #[test]
    fn a_rehash_reverses_the_nodes_that_stay_together() {
        // 0, 10 and 5 share bucket 0 of two and of five buckets. Growing to
        // five moves 10, then 0, each to the front, so 0 leads 10 until 5
        // arrives in front of both.
        assert_eq!(iteration_order(&[0, 10]).unwrap(), [10, 0]);
        assert_eq!(iteration_order(&[0, 10, 5]).unwrap(), [5, 0, 10]);
        // The upper 32 bits do not choose the bucket.
        assert_eq!(
            iteration_order(&[0x1_0000_0001, 2]).unwrap(),
            [2, 0x1_0000_0001]
        );
    }

    #[test]
    fn the_policy_grows_on_the_first_third_and_sixth_insert() {
        let mut table = ObjectTable::default();
        let mut counts = Vec::new();
        for guid in 0..48 {
            assert_eq!(table.insert(guid), Some(true));
            counts.push(table.bucket_count());
        }
        // Growth points: sizes 1, 3, 6, 12, 24 and 48.
        assert_eq!(&counts[..6], [2, 2, 5, 5, 5, 11]);
        assert_eq!(counts[10], 11);
        assert_eq!(counts[11], 23);
        assert_eq!(counts[22], 23);
        assert_eq!(counts[23], 47);
        assert_eq!(counts[47], 97);
        // A repeated key keeps its node and does not count.
        assert_eq!(table.insert(7), Some(false));
        assert_eq!(table.len(), 48);
    }

    #[test]
    fn a_cleared_table_keeps_its_buckets_until_it_refills() {
        let mut table = ObjectTable::default();
        for guid in [100, 200, 300, 400, 500, 600] {
            table.insert(guid);
        }
        assert_eq!(table.bucket_count(), 11);
        table.clear();
        // Eleven inserts fit without a rehash: 11 and 22 share bucket 0, the
        // later one first, and 1 and 12 share bucket 1.
        for guid in [11, 1, 22, 12, 3, 4, 5, 6, 7, 8, 9] {
            table.insert(guid);
        }
        assert_eq!(table.bucket_count(), 11);
        assert_eq!(
            table.iter().collect::<Vec<_>>(),
            [22, 11, 12, 1, 3, 4, 5, 6, 7, 8, 9]
        );
        // The twelfth grows the table to 23 buckets, where no two of these
        // keys share a bucket.
        table.insert(23);
        assert_eq!(table.bucket_count(), 23);
        assert_eq!(
            table.iter().collect::<Vec<_>>(),
            [23, 1, 3, 4, 5, 6, 7, 8, 9, 11, 12, 22]
        );
    }

    #[test]
    fn erase_keeps_the_order_and_the_buckets() {
        let mut table = ObjectTable::default();
        for guid in [0, 5, 10, 1] {
            table.insert(guid);
        }
        // Five buckets: 10 entered after the growth and leads 0 and 5.
        assert_eq!(table.iter().collect::<Vec<_>>(), [10, 5, 0, 1]);
        assert!(table.erase(5));
        assert!(!table.erase(5));
        assert_eq!(table.iter().collect::<Vec<_>>(), [10, 0, 1]);
        // Size 3 again: the next two inserts need no rehash.
        table.insert(15);
        table.insert(20);
        assert_eq!(table.bucket_count(), 5);
        assert_eq!(table.iter().collect::<Vec<_>>(), [20, 15, 10, 0, 1]);
    }

    #[test]
    fn created_objects_follow_the_published_table_until_the_next_step() {
        // The load moved three objects; the pending table kept five buckets.
        let mut tables = SimulatorTables::after_pending_adds(1, &[1, 2, 3]).unwrap();
        assert_eq!(tables.all_objects(), [1, 2, 3]);
        tables.add_created(7).unwrap();
        tables.add_created(5).unwrap();
        tables.add_created(12).unwrap();
        // 12 and 7 share pending bucket 2 of five; 12 is newer.
        assert_eq!(tables.all_objects(), [1, 2, 3, 5, 12, 7]);
        assert_eq!(tables.published_objects(), [1, 2, 3]);
        tables.step().unwrap();
        // The step inserts 5, 12 and 7 into the published table: its sixth
        // node grows it to eleven buckets, and 12 shares bucket 1 with 1.
        assert_eq!(tables.all_objects(), [12, 1, 2, 3, 5, 7]);
        assert_eq!(tables.published_objects(), tables.all_objects());
        assert_eq!(tables.pending.len(), 0);
        assert_eq!(tables.pending.bucket_count(), 5);
    }

    #[test]
    fn removed_objects_are_skipped_then_erased_by_the_step() {
        let mut tables = SimulatorTables::after_pending_adds(1, &[1, 2, 3]).unwrap();
        tables.add_created(4).unwrap();
        tables.destroy(2);
        tables.destroy(4);
        tables.destroy(4);
        tables.destroy(9);
        assert_eq!(tables.removals, [2, 4, 4]);
        assert_eq!(tables.all_objects(), [1, 3]);
        assert_eq!(tables.published_objects(), [1, 3]);
        tables.step().unwrap();
        assert!(tables.removals.is_empty());
        assert!(!tables.contains(2) && !tables.contains(4));
        // The doomed 4 entered the published table first: it was its fourth
        // node, so the table stays at five buckets.
        assert_eq!(tables.published.bucket_count(), 5);
        assert_eq!(tables.all_objects(), [1, 3]);
    }

    #[test]
    fn the_loading_move_rejects_a_repeated_guid() {
        assert!(SimulatorTables::after_pending_adds(1, &[1, 2, 1]).is_none());
    }
}
