use std::{collections::BTreeMap, fs::File, io::Read, io::Write, path::Path};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

use super::{
    milliseconds,
    tracy::{zone_kind, ManagedBoundary, ZoneKind, WORKLOAD_ZONE},
};

const HEADERS: [&str; 7] = [
    "name",
    "src_file",
    "src_line",
    "ns_since_start",
    "exec_time_ns",
    "thread",
    "value",
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Interval {
    start: i64,
    end: i64,
}

impl Interval {
    fn duration(self) -> u64 {
        self.start.abs_diff(self.end)
    }

    fn within(self, window: Self) -> Option<Self> {
        let start = self.start.max(window.start);
        let end = self.end.min(window.end);
        (start < end).then_some(Self { start, end })
    }
}

#[derive(Deserialize)]
struct TimelineZone {
    name: String,
    ns_since_start: i64,
    exec_time_ns: i64,
    thread: u64,
}

impl TimelineZone {
    fn interval(&self) -> Result<Interval> {
        ensure!(
            self.exec_time_ns >= 0,
            "negative Tracy duration in {}",
            self.name
        );
        let end = self
            .ns_since_start
            .checked_add(self.exec_time_ns)
            .with_context(|| format!("Tracy interval endpoint overflow in {}", self.name))?;
        Ok(Interval {
            start: self.ns_since_start,
            end,
        })
    }
}

#[derive(Default)]
struct Intervals {
    native: Vec<Interval>,
    waits: Vec<Interval>,
    managed: Vec<(i64, ManagedBoundary)>,
}

#[derive(Default)]
struct ManagedCoverage {
    paired: u64,
    unpaired: u64,
    ambiguous: u64,
    invalidated: u64,
}

struct ThreadTime {
    managed_ns: u64,
    native_ns: u64,
    wait_ns: u64,
}

pub(super) struct Timeline {
    driver_thread: u64,
    elapsed_ns: u64,
    threads: BTreeMap<u64, ThreadTime>,
    managed_coverage: ManagedCoverage,
}

pub(super) fn read(path: &Path) -> Result<Timeline> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    summarize(file).with_context(|| format!("read unwrapped Tracy export {}", path.display()))
}

fn summarize(input: impl Read) -> Result<Timeline> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'|')
        .quoting(false)
        .from_reader(input);
    ensure!(
        reader.headers()?.iter().eq(HEADERS),
        "expected per-zone Tracy columns from tracy-csvexport --unwrap --sep '|' <trace>"
    );

    let mut workload = None;
    let mut threads = BTreeMap::<u64, Intervals>::new();
    for row in reader.deserialize::<TimelineZone>() {
        let row = row?;
        let interval = row.interval()?;
        match zone_kind(&row.name) {
            Some(ZoneKind::Workload) => {
                ensure!(workload.is_none(), "more than one {WORKLOAD_ZONE} zone");
                ensure!(interval.duration() > 0, "empty {WORKLOAD_ZONE} interval");
                workload = Some((row.thread, interval));
            }
            Some(ZoneKind::Native) => threads.entry(row.thread).or_default().native.push(interval),
            Some(ZoneKind::Wait) => threads.entry(row.thread).or_default().waits.push(interval),
            Some(ZoneKind::Managed(boundary)) => threads
                .entry(row.thread)
                .or_default()
                .managed
                .push((interval.start, boundary)),
            None => {}
        }
    }
    let (driver_thread, window) =
        workload.with_context(|| format!("missing {WORKLOAD_ZONE} zone"))?;
    threads.entry(driver_thread).or_default();
    let mut managed_coverage = ManagedCoverage::default();
    let threads = threads
        .into_iter()
        .filter_map(|(thread, mut intervals)| {
            let wait_ns = union_ns(&mut intervals.waits, window);
            intervals.native.append(&mut intervals.waits);
            let native_and_wait_ns = union_ns(&mut intervals.native, window);
            managed_coverage.add_intervals(&mut intervals.managed, window, &mut intervals.native);
            let observed_ns = union_ns(&mut intervals.native, window);
            (observed_ns > 0 || thread == driver_thread).then_some((
                thread,
                ThreadTime {
                    managed_ns: observed_ns - native_and_wait_ns,
                    native_ns: native_and_wait_ns - wait_ns,
                    wait_ns,
                },
            ))
        })
        .collect();
    Ok(Timeline {
        driver_thread,
        elapsed_ns: window.duration(),
        threads,
        managed_coverage,
    })
}

impl ManagedCoverage {
    fn add_intervals(
        &mut self,
        boundaries: &mut [(i64, ManagedBoundary)],
        window: Interval,
        intervals: &mut Vec<Interval>,
    ) {
        boundaries.sort_unstable_by_key(|&(timestamp, _)| timestamp);
        let mut start = None;
        for same_time in boundaries.chunk_by(|first, second| first.0 == second.0) {
            if same_time.len() > 1 {
                self.ambiguous += same_time.len() as u64;
                self.unpaired += u64::from(start.take().is_some());
                self.invalidated += same_time
                    .iter()
                    .filter(|(_, boundary)| matches!(boundary, ManagedBoundary::Invalidated))
                    .count() as u64;
                continue;
            }
            let (timestamp, ref boundary) = same_time[0];
            match boundary {
                ManagedBoundary::Enter => {
                    self.unpaired += u64::from(start.replace(timestamp).is_some());
                }
                ManagedBoundary::Leave => {
                    if let Some(start) = start.take() {
                        if let Some(interval) = (Interval {
                            start,
                            end: timestamp,
                        })
                        .within(window)
                        {
                            self.paired += 1;
                            intervals.push(interval);
                        }
                    } else {
                        self.unpaired += 1;
                    }
                }
                ManagedBoundary::Invalidated => {
                    self.invalidated += 1;
                    start = None;
                }
            }
        }
        self.unpaired += u64::from(start.is_some());
    }
}

fn union_ns(intervals: &mut [Interval], window: Interval) -> u64 {
    intervals.sort_unstable();
    let mut covered = 0;
    let mut end = window.start;
    for interval in intervals.iter().filter_map(|value| value.within(window)) {
        let uncovered_start = interval.start.max(end);
        if uncovered_start < interval.end {
            covered += uncovered_start.abs_diff(interval.end);
            end = interval.end;
        }
    }
    covered
}

impl Timeline {
    pub(super) fn write(&self, output: &mut impl Write) -> Result<()> {
        writeln!(output, "\n## Tracy workload timeline\n")?;
        writeln!(
            output,
            "Workload wall time: {} ms. Each thread uses this window as its denominator. Waits take precedence over native zones, then selected managed frames.",
            milliseconds(self.elapsed_ns.into())
        )?;
        writeln!(
            output,
            "Only completed zones and paired managed boundaries are observed. These are elapsed intervals. Worker lifetimes are unknown and rows can overlap across threads.\n"
        )?;
        writeln!(
            output,
            "Managed frame pairs in the window: {}. Trace boundaries unpaired: {}, ambiguous: {}, invalidated: {}.\n",
            self.managed_coverage.paired,
            self.managed_coverage.unpaired,
            self.managed_coverage.ambiguous,
            self.managed_coverage.invalidated
        )?;
        writeln!(
            output,
            "| Thread | Observed managed frames outside native and waits | Native outside scheduler waits | Scheduler waits | Unclassified |"
        )?;
        writeln!(output, "| --- | ---: | ---: | ---: | ---: |")?;
        for (thread, time) in &self.threads {
            let (label, unclassified) = if *thread == self.driver_thread {
                (
                    format!("{thread} (driver)"),
                    self.share(self.elapsed_ns - time.managed_ns - time.native_ns - time.wait_ns),
                )
            } else {
                (thread.to_string(), "—".to_owned())
            };
            writeln!(
                output,
                "| {label} | {} | {} | {} | {unclassified} |",
                self.share(time.managed_ns),
                self.share(time.native_ns),
                self.share(time.wait_ns)
            )?;
        }
        Ok(())
    }

    fn share(&self, elapsed_ns: u64) -> String {
        let basis_points = u128::from(elapsed_ns) * 10_000 / u128::from(self.elapsed_ns);
        format!(
            "{} ms ({}.{:02}%)",
            milliseconds(elapsed_ns.into()),
            basis_points / 100,
            basis_points % 100
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile_summary::tracy::{
        MANAGED_ENTER_ZONE, MANAGED_INVALIDATED_ZONE, MANAGED_LEAVE_ZONE,
    };
    use proptest::prelude::*;

    fn trace(zones: &[(&str, i64, i64, u64)]) -> String {
        let mut csv = HEADERS.join("|") + "\n";
        for (name, start, duration, thread) in zones {
            csv.push_str(&format!(
                "{name}|C:\\source,file.rs|1|{start}|{duration}|{thread}|\n"
            ));
        }
        csv
    }

    #[test]
    fn measures_nonoverlapping_time_within_the_window_on_each_thread() -> Result<()> {
        let csv = trace(&[
            ("oh-scriptcore::call", 0, 45_000_000, 1),
            ("oh-scriptcore::nested", 20_000_000, 10_000_000, 1),
            ("oh-scripthost::driver_idle_wait", 30_000_000, 20_000_000, 1),
            ("oh-scripthost::driver_idle_wait", 35_000_000, 10_000_000, 1),
            ("oh-scriptcore::another", 95_000_000, 20_000_000, 1),
            ("oh-scriptcore::worker", 20_000_000, 10_000_000, 2),
            (
                "oh-scripthost::worker_permit_wait",
                26_000_000,
                10_000_000,
                2,
            ),
            ("oh-scriptcore::outside", 0, 10_000_000, 3),
            ("unrelated", 10_000_000, 90_000_000, 4),
            (WORKLOAD_ZONE, 10_000_000, 90_000_000, 1),
        ]);
        let timeline = summarize(csv.as_bytes())?;
        let mut output = Vec::new();
        timeline.write(&mut output)?;
        let report = String::from_utf8(output)?;
        assert_eq!(timeline.threads.len(), 2);
        assert!(report.contains("Workload wall time: 90.000 ms"));
        assert!(report.contains(
            "| 1 (driver) | 0.000 ms (0.00%) | 25.000 ms (27.77%) | 20.000 ms (22.22%) | 45.000 ms (50.00%) |"
        ));
        assert!(
            report.contains("| 2 | 0.000 ms (0.00%) | 6.000 ms (6.66%) | 10.000 ms (11.11%) | — |")
        );
        Ok(())
    }

    #[test]
    fn continuous_permit_wait_covers_wakeups_only_on_the_blocked_thread() -> Result<()> {
        let csv = trace(&[
            (WORKLOAD_ZONE, 10, 90, 1),
            ("oh-scripthost::worker_permit_wait", 30, 60, 2),
            ("oh-scriptcore::oh_task_dispatch", 45, 10, 1),
            ("oh-scriptcore::oh_task_dispatch", 75, 5, 1),
            ("oh-scriptcore::sleep", 20, 75, 2),
            (MANAGED_ENTER_ZONE, 10, 1, 2),
            (MANAGED_LEAVE_ZONE, 100, 1, 2),
            ("oh-scripthost::worker_permit_wait", 4, 120, 3),
        ]);
        let timeline = summarize(csv.as_bytes())?;
        assert_eq!(timeline.threads[&1].native_ns, 15);
        assert_eq!(timeline.threads[&1].wait_ns, 0);
        assert_eq!(timeline.threads[&2].wait_ns, 60);
        assert_eq!(timeline.threads[&2].native_ns, 15);
        assert_eq!(timeline.threads[&2].managed_ns, 15);
        assert_eq!(timeline.threads[&3].wait_ns, 90);
        Ok(())
    }

    #[test]
    fn pairs_managed_boundaries_by_thread_and_uses_start_timestamps_for_intervals() -> Result<()> {
        let csv = trace(&[
            (WORKLOAD_ZONE, 10, 90, 1),
            (MANAGED_ENTER_ZONE, 0, 27, 1),
            (MANAGED_ENTER_ZONE, 30, 1, 1),
            (MANAGED_ENTER_ZONE, 55, 1, 1),
            (MANAGED_ENTER_ZONE, 100, 1, 1),
            (MANAGED_LEAVE_ZONE, 25, 7, 1),
            (MANAGED_LEAVE_ZONE, 50, 1, 1),
            (MANAGED_LEAVE_ZONE, 95, 1, 1),
            (MANAGED_LEAVE_ZONE, 110, 1, 1),
            ("oh-scriptcore::call", 20, 20, 1),
            ("oh-scripthost::driver_idle_wait", 35, 20, 1),
            (MANAGED_LEAVE_ZONE, 14, 1, 2),
            (MANAGED_ENTER_ZONE, 15, 1, 2),
            (MANAGED_INVALIDATED_ZONE, 19, 1, 2),
            (MANAGED_LEAVE_ZONE, 22, 1, 2),
            (MANAGED_ENTER_ZONE, 29, 1, 2),
            (MANAGED_LEAVE_ZONE, 29, 1, 2),
            (MANAGED_ENTER_ZONE, 40, 1, 2),
            (MANAGED_LEAVE_ZONE, 42, 1, 2),
            (MANAGED_ENTER_ZONE, 80, 1, 2),
        ]);
        let timeline = summarize(csv.as_bytes())?;
        assert_eq!(timeline.threads[&1].managed_ns, 50);
        assert_eq!(timeline.threads[&1].native_ns, 15);
        assert_eq!(timeline.threads[&1].wait_ns, 20);
        assert_eq!(timeline.threads[&2].managed_ns, 2);
        assert_eq!(timeline.managed_coverage.paired, 4);
        assert_eq!(timeline.managed_coverage.unpaired, 3);
        assert_eq!(timeline.managed_coverage.ambiguous, 2);
        assert_eq!(timeline.managed_coverage.invalidated, 1);
        Ok(())
    }

    #[test]
    fn rejects_incomplete_workload_markers_and_invalid_intervals() {
        for (zones, error) in [
            (vec![], "missing"),
            (vec![(WORKLOAD_ZONE, 0, 0, 1)], "empty"),
            (vec![(WORKLOAD_ZONE, 0, 1, 1); 2], "more than one"),
            (vec![(WORKLOAD_ZONE, 0, -1, 1)], "negative"),
            (
                vec![
                    (WORKLOAD_ZONE, 0, 1, 1),
                    ("oh-scriptcore::call", i64::MAX, 1, 1),
                ],
                "overflow",
            ),
        ] {
            let result = summarize(trace(&zones).as_bytes());
            assert!(matches!(result, Err(cause) if cause.to_string().contains(error)));
        }
    }

    proptest! {
        #[test]
        fn malformed_csv_does_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
            let input = [HEADERS.join("|").as_bytes(), b"\n", bytes.as_slice()].concat();
            let _ = summarize(input.as_slice());
        }
    }
}
