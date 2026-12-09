use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

const AGGREGATE_HEADERS: [&str; 10] = [
    "name",
    "src_file",
    "src_line",
    "total_ns",
    "total_perc",
    "counts",
    "mean_ns",
    "min_ns",
    "max_ns",
    "std_ns",
];

pub(super) const WORKLOAD_ZONE: &str = "oh-scriptcore::profile_workload";
pub(super) const MANAGED_ENTER_ZONE: &str = "oh-scripthost::managed_frame_enter";
pub(super) const MANAGED_LEAVE_ZONE: &str = "oh-scripthost::managed_frame_leave";
pub(super) const MANAGED_INVALIDATED_ZONE: &str = "oh-scripthost::managed_frame_invalidated";

pub(super) enum ManagedBoundary {
    Enter,
    Leave,
    Invalidated,
}

pub(super) enum ZoneKind {
    Workload,
    Native,
    Wait,
    Managed(ManagedBoundary),
}

pub(super) fn zone_kind(name: &str) -> Option<ZoneKind> {
    match name {
        WORKLOAD_ZONE => Some(ZoneKind::Workload),
        MANAGED_ENTER_ZONE => Some(ZoneKind::Managed(ManagedBoundary::Enter)),
        MANAGED_LEAVE_ZONE => Some(ZoneKind::Managed(ManagedBoundary::Leave)),
        MANAGED_INVALIDATED_ZONE => Some(ZoneKind::Managed(ManagedBoundary::Invalidated)),
        "oh-scripthost::driver_idle_wait" | "oh-scripthost::worker_permit_wait" => {
            Some(ZoneKind::Wait)
        }
        name if name.starts_with("oh-scriptcore::") => Some(ZoneKind::Native),
        _ => None,
    }
}

#[derive(Debug)]
pub(super) struct TracySummary {
    pub(super) native: Vec<Zone>,
    pub(super) waits: Vec<Zone>,
}

#[derive(Debug)]
pub(super) struct Zone {
    pub(super) name: String,
    pub(super) calls: u128,
    pub(super) total_ns: u128,
}

#[derive(Deserialize)]
struct AggregateZone {
    name: String,
    counts: u64,
    total_ns: u64,
}

pub(super) fn read(path: &Path) -> Result<TracySummary> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    summarize(file).with_context(|| format!("read Tracy aggregate export {}", path.display()))
}

fn summarize(input: impl Read) -> Result<TracySummary> {
    // Tracy 0.15 writes raw fields, so an export must use a separator
    // that does not occur in the zone names or source paths.
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'|')
        .quoting(false)
        .from_reader(input);
    let headers = reader.headers()?;
    ensure!(
        AGGREGATE_HEADERS
            .iter()
            .all(|required| headers.iter().any(|header| header == *required)),
        "expected aggregate Tracy columns from tracy-csvexport --sep '|' <trace>"
    );

    let mut native = BTreeMap::new();
    let mut waits = BTreeMap::new();
    for row in reader.deserialize::<AggregateZone>() {
        let AggregateZone {
            name,
            counts,
            total_ns,
        } = row?;
        let zones = match zone_kind(&name) {
            Some(ZoneKind::Wait) => &mut waits,
            Some(ZoneKind::Native) => &mut native,
            _ => continue,
        };
        let zone = zones.entry(name.clone()).or_insert(Zone {
            name,
            calls: 0,
            total_ns: 0,
        });
        zone.calls += u128::from(counts);
        zone.total_ns += u128::from(total_ns);
    }

    ensure!(!native.is_empty(), "no oh-scriptcore zones in Tracy export");
    Ok(TracySummary {
        native: ranked(native),
        waits: ranked(waits),
    })
}

fn ranked(zones: BTreeMap<String, Zone>) -> Vec<Zone> {
    let mut ranked: Vec<_> = zones.into_values().collect();
    ranked.sort_unstable_by(|a, b| {
        b.total_ns
            .cmp(&a.total_ns)
            .then_with(|| a.name.cmp(&b.name))
    });
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str =
        "name|src_file|src_line|total_ns|total_perc|counts|mean_ns|min_ns|max_ns|std_ns";

    #[test]
    fn folds_source_rows_and_separates_scheduler_waits() -> Result<()> {
        let input = format!(
            "{HEADER}\n\
             oh-scriptcore::B|C:\\some,path.rs|1|7|1|1|7|7|7|0\n\
             oh-scriptcore::A|a.rs|2|3|1|2|1|1|2|0\n\
             oh-scriptcore::A|b.rs|3|4|1|1|4|4|4|0\n\
             oh-scriptcore::profile_workload|a.rs|3|100|1|1|100|100|100|0\n\
             {MANAGED_ENTER_ZONE}|managed.rs|4|7|1|1|7|7|7|0\n\
             {MANAGED_LEAVE_ZONE}|managed.rs|4|7|1|1|7|7|7|0\n\
             {MANAGED_INVALIDATED_ZONE}|managed.rs|4|7|1|1|7|7|7|0\n\
             oh-scripthost::driver_idle_wait|driver.rs|4|15|1|2|7|7|8|0\n\
             oh-scripthost::worker_permit_wait|worker.rs|5|21|1|1|21|21|21|0\n\
             oh-scripthost::unrelated|worker.rs|6|200|1|1|200|200|200|0\n"
        );
        let summary = summarize(input.as_bytes())?;
        assert_eq!(summary.native.len(), 2);
        assert_eq!(summary.native[0].name, "oh-scriptcore::A");
        assert_eq!(summary.native[0].calls, 3);
        assert_eq!(summary.native[0].total_ns, 7);
        assert_eq!(summary.native[1].name, "oh-scriptcore::B");
        assert_eq!(summary.waits.len(), 2);
        assert_eq!(summary.waits[0].name, "oh-scripthost::worker_permit_wait");
        Ok(())
    }

    #[test]
    fn rejects_incorrect_delimiters_missing_native_zones_and_bad_counts() {
        let comma_header = HEADER.replace('|', ",");
        assert!(summarize(comma_header.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("--sep '|'"));
        assert!(summarize(HEADER.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("no oh-scriptcore zones"));
        let invalid = format!("{HEADER}\noh-scriptcore::A|a.rs|1|2|1|NaN|2|2|2|0\n");
        assert!(summarize(invalid.as_bytes()).is_err());
    }
}
