use std::{collections::BTreeMap, fs::File, io::Read, io::Write, path::Path};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

use super::{
    milliseconds,
    tracy::{zone_kind, ZoneKind, WORKLOAD_ZONE},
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
}

struct ThreadTime {
    native_ns: u64,
    wait_ns: u64,
}

pub(super) struct Timeline {
    driver_thread: u64,
    elapsed_ns: u64,
    threads: BTreeMap<u64, ThreadTime>,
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
            None => {}
        }
    }
    let (driver_thread, window) =
        workload.with_context(|| format!("missing {WORKLOAD_ZONE} zone"))?;
    threads.entry(driver_thread).or_default();
    let threads = threads
        .into_iter()
        .filter_map(|(thread, mut intervals)| {
            let wait_ns = union_ns(&mut intervals.waits, window);
            intervals.native.append(&mut intervals.waits);
            let observed_ns = union_ns(&mut intervals.native, window);
            (observed_ns > 0 || thread == driver_thread).then_some((
                thread,
                ThreadTime {
                    native_ns: observed_ns - wait_ns,
                    wait_ns,
                },
            ))
        })
        .collect();
    Ok(Timeline {
        driver_thread,
        elapsed_ns: window.duration(),
        threads,
    })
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
            "Workload wall time: {} ms. Each thread uses this window as its denominator. Scheduler waits take precedence over overlapping native zones.",
            milliseconds(self.elapsed_ns.into())
        )?;
        writeln!(
            output,
            "Only completed zones are observed. Worker durations are lower bounds and worker lifetimes are unknown. The unclassified driver time can include Mono, JIT, GC and other work. Rows can overlap across threads.\n"
        )?;
        writeln!(
            output,
            "| Thread | Native outside scheduler waits | Scheduler waits | Unclassified |"
        )?;
        writeln!(output, "| --- | ---: | ---: | ---: |")?;
        for (thread, time) in &self.threads {
            let (label, unclassified) = if *thread == self.driver_thread {
                (
                    format!("{thread} (driver)"),
                    self.share(self.elapsed_ns - time.native_ns - time.wait_ns),
                )
            } else {
                (thread.to_string(), "—".to_owned())
            };
            writeln!(
                output,
                "| {label} | {} | {} | {unclassified} |",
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
            "| 1 (driver) | 25.000 ms (27.77%) | 20.000 ms (22.22%) | 45.000 ms (50.00%) |"
        ));
        assert!(report.contains("| 2 | 6.000 ms (6.66%) | 10.000 ms (11.11%) | — |"));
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
