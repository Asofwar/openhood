//! Synthetic benchmark and differential run for `oh_scriptcore::parallel`.
//!
//! Models the native side of a simulation tick with generated data only:
//! route planning on an obstacle grid and range/lot queries over moving
//! objects. Each scenario runs once in the sequential reference mode and once
//! with worker threads and caching, then compares the event journals.
//!
//! ```sh
//! cargo run --release -p oh-scriptcore --example parallel_natives -- [workers]
//! ```

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oh_scriptcore::parallel::{
    configured_workers, EventJournal, QueryCache, Scope, Speculation, TickJobs, WorkerPool,
    WorldGenerations,
};

const GRID: usize = 384;
const TICKS: u64 = 30;
const AGENTS: usize = 24;
const OBJECTS: usize = 3000;
const LOTS: u64 = 24;
const QUERIES_PER_TICK: usize = 400;
const MOVES_PER_TICK: usize = 6;
/// Managed work between setting a destination and calling `Route_Plan`.
const MANAGED_GAP: Duration = Duration::from_micros(400);

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn spin(duration: Duration) {
    let start = Instant::now();
    while start.elapsed() < duration {
        std::hint::spin_loop();
    }
}

// ---------------------------------------------------------------- routes

struct Grid {
    blocked: Vec<bool>,
}

impl Grid {
    fn generate(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let blocked = (0..GRID * GRID).map(|_| rng.below(100) < 28).collect();
        Self { blocked }
    }

    fn free_cell(&self, rng: &mut Rng) -> usize {
        loop {
            let cell = rng.below(GRID * GRID);
            if !self.blocked[cell] {
                return cell;
            }
        }
    }

    /// Octile A* with deterministic tie-breaking; returns (cost, path digest).
    fn plan(&self, start: usize, goal: usize) -> (u32, u64) {
        let (gx, gy) = ((goal % GRID) as i64, (goal / GRID) as i64);
        let heuristic = |cell: usize| {
            let dx = ((cell % GRID) as i64 - gx).unsigned_abs() as u32;
            let dy = ((cell / GRID) as i64 - gy).unsigned_abs() as u32;
            10 * dx.max(dy) + 4 * dx.min(dy)
        };
        let mut cost = vec![u32::MAX; GRID * GRID];
        let mut parent = vec![u32::MAX; GRID * GRID];
        let mut open = BinaryHeap::new();
        cost[start] = 0;
        open.push(Reverse((heuristic(start), start)));
        while let Some(Reverse((_, cell))) = open.pop() {
            if cell == goal {
                let mut digest = 0xcbf2_9ce4_8422_2325u64;
                let mut at = goal;
                while at != start {
                    digest = (digest ^ at as u64).wrapping_mul(0x0100_0000_01b3);
                    at = parent[at] as usize;
                }
                return (cost[goal], digest);
            }
            let (x, y) = ((cell % GRID) as i64, (cell / GRID) as i64);
            for (dx, dy, step) in [
                (1, 0, 10),
                (-1, 0, 10),
                (0, 1, 10),
                (0, -1, 10),
                (1, 1, 14),
                (1, -1, 14),
                (-1, 1, 14),
                (-1, -1, 14),
            ] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= GRID as i64 || ny >= GRID as i64 {
                    continue;
                }
                let next = ny as usize * GRID + nx as usize;
                if self.blocked[next] {
                    continue;
                }
                let candidate = cost[cell] + step;
                if candidate < cost[next] {
                    cost[next] = candidate;
                    parent[next] = cell as u32;
                    open.push(Reverse((candidate + heuristic(next), next)));
                }
            }
        }
        (u32::MAX, 0)
    }
}

fn payload(cost: u32, digest: u64) -> Vec<u8> {
    let mut bytes = cost.to_le_bytes().to_vec();
    bytes.extend_from_slice(&digest.to_le_bytes());
    bytes
}

/// Synchronous `Route_Plan`, with planning started when the destination is set.
fn routes_sync(workers: usize) -> (EventJournal, Duration, Duration) {
    let grid = Arc::new(Grid::generate(7));
    let pool = Arc::new(WorkerPool::new(workers));
    let mut speculation = Speculation::new(Arc::clone(&pool), AGENTS * 2);
    let mut rng = Rng(11);
    let mut journal = EventJournal::new();
    let mut native = Duration::ZERO;
    let wall = Instant::now();
    for tick in 0..TICKS {
        let requests: Vec<_> = (0..AGENTS)
            .map(|agent| (agent, grid.free_cell(&mut rng), grid.free_cell(&mut rng)))
            .collect();
        // Each sim's task runs alone: it sets the destination, runs more
        // managed code and then blocks in Route_Plan. Only that gap overlaps.
        for &(agent, start, goal) in &requests {
            let key = (agent, start, goal, tick);
            let grid_job = Arc::clone(&grid);
            let started = Instant::now();
            speculation.start(key, move || grid_job.plan(start, goal));
            native += started.elapsed();
            spin(MANAGED_GAP);
            let started = Instant::now();
            let (cost, digest) = speculation
                .take(&key, || grid.plan(start, goal))
                .expect("route job panicked");
            native += started.elapsed();
            journal.record(tick, "Route_Plan", &payload(cost, digest));
        }
    }
    (journal, native, wall.elapsed())
}

/// Asynchronous planning delivered at the next tick in submission order.
fn routes_next_tick(workers: usize) -> (EventJournal, Duration, Duration) {
    let grid = Arc::new(Grid::generate(7));
    let mut jobs = TickJobs::new(Arc::new(WorkerPool::new(workers)));
    let mut rng = Rng(13);
    let mut journal = EventJournal::new();
    let mut native = Duration::ZERO;
    let wall = Instant::now();
    for tick in 0..=TICKS {
        let started = Instant::now();
        for (ticket, result) in jobs.drain_due(tick) {
            let (cost, digest) = result.expect("route job panicked");
            let mut bytes = ticket.to_le_bytes().to_vec();
            bytes.extend(payload(cost, digest));
            journal.record(tick, "RouteReady", &bytes);
        }
        if tick < TICKS {
            for _ in 0..AGENTS {
                let (start, goal) = (grid.free_cell(&mut rng), grid.free_cell(&mut rng));
                let grid_job = Arc::clone(&grid);
                jobs.submit(tick, 1, move || grid_job.plan(start, goal));
            }
        }
        native += started.elapsed();
        spin(MANAGED_GAP * AGENTS as u32);
    }
    (journal, native, wall.elapsed())
}

// --------------------------------------------------------------- queries

#[derive(Clone, Copy)]
struct Object {
    lot: u64,
    x: f32,
    z: f32,
}

fn lot_origin(lot: u64) -> (f32, f32) {
    ((lot % 6) as f32 * 60.0, (lot / 6) as f32 * 60.0)
}

fn in_range(objects: &[Object], x: f32, z: f32, radius: f32) -> Vec<u32> {
    objects
        .iter()
        .enumerate()
        .filter(|(_, o)| (o.x - x).powi(2) + (o.z - z).powi(2) <= radius * radius)
        .map(|(i, _)| i as u32)
        .collect()
}

fn on_lot(objects: &[Object], lot: u64) -> Vec<u32> {
    objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.lot == lot)
        .map(|(i, _)| i as u32)
        .collect()
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Query {
    Range { lot: u64, spot: u8, radius: u8 },
    Lot(u64),
}

fn queries(cached: bool) -> (EventJournal, Duration, u64) {
    let mut rng = Rng(17);
    let mut objects: Vec<Object> = (0..OBJECTS)
        .map(|_| {
            let lot = rng.next() % LOTS;
            let (ox, oz) = lot_origin(lot);
            Object {
                lot,
                x: ox + rng.below(5000) as f32 / 100.0,
                z: oz + rng.below(5000) as f32 / 100.0,
            }
        })
        .collect();
    let mut generations = WorldGenerations::new();
    let mut cache = QueryCache::new(4096);
    let mut journal = EventJournal::new();
    let mut native = Duration::ZERO;
    for tick in 0..TICKS {
        for _ in 0..MOVES_PER_TICK {
            let index = rng.below(OBJECTS);
            objects[index].x += 0.5;
            generations.touch(Some(objects[index].lot));
        }
        for _ in 0..QUERIES_PER_TICK {
            // Sims ask about a few hot spots on a few active lots.
            let query = if rng.below(4) == 0 {
                Query::Lot(rng.next() % 6)
            } else {
                Query::Range {
                    lot: rng.next() % 6,
                    spot: rng.below(8) as u8,
                    radius: 4 + rng.below(3) as u8 * 4,
                }
            };
            let started = Instant::now();
            let run = || match query {
                Query::Lot(lot) => on_lot(&objects, lot),
                Query::Range { lot, spot, radius } => {
                    let (ox, oz) = lot_origin(lot);
                    let x = ox + 6.0 * f32::from(spot);
                    in_range(&objects, x, oz + 25.0, f32::from(radius))
                }
            };
            let scope = match query {
                Query::Lot(lot) => Scope::Lot(lot),
                Query::Range { .. } => Scope::World,
            };
            let result = if cached {
                cache.get_or_query(&generations, query.clone(), scope, run)
            } else {
                run()
            };
            native += started.elapsed();
            let bytes: Vec<u8> = result.iter().flat_map(|id| id.to_le_bytes()).collect();
            journal.record(tick, "Query", &bytes);
        }
    }
    (journal, native, cache.stats().hits)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn compare(name: &str, reference: &EventJournal, candidate: &EventJournal) {
    match reference.first_divergence(candidate) {
        None => println!(
            "{name}: journals match ({} events, digest {:016x})",
            reference.entries().len(),
            reference.digest()
        ),
        Some(divergence) => panic!("{name}: {divergence}"),
    }
}

fn main() {
    let workers = std::env::args()
        .nth(1)
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(configured_workers)
        .max(2);
    println!(
        "workers: {workers}, cores: {}",
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );

    let (seq, seq_native, seq_wall) = routes_sync(0);
    let (par, par_native, par_wall) = routes_sync(workers);
    compare("Route_Plan with speculation", &seq, &par);
    println!(
        "  native {:.1} -> {:.1} ms, tick wall {:.1} -> {:.1} ms",
        ms(seq_native),
        ms(par_native),
        ms(seq_wall),
        ms(par_wall)
    );

    let (seq, seq_native, seq_wall) = routes_next_tick(0);
    let (par, par_native, par_wall) = routes_next_tick(workers);
    compare("routes delivered next tick", &seq, &par);
    println!(
        "  native {:.1} -> {:.1} ms, tick wall {:.1} -> {:.1} ms",
        ms(seq_native),
        ms(par_native),
        ms(seq_wall),
        ms(par_wall)
    );

    let (seq, seq_native, _) = queries(false);
    let (par, par_native, hits) = queries(true);
    compare("world queries with cache", &seq, &par);
    println!(
        "  native {:.1} -> {:.1} ms, cache hits {hits} of {}",
        ms(seq_native),
        ms(par_native),
        TICKS as usize * QUERIES_PER_TICK
    );
}
