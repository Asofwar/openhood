//! Report structure and capture coverage for the P01 profiling tools.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Write},
    path::Path,
};

use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize};

#[path = "profile_summary/timeline.rs"]
mod timeline;
#[path = "profile_summary/tracy.rs"]
mod tracy;

const TOP_ROWS: usize = 30;

#[derive(Deserialize)]
struct MonoReport {
    capture: Capture,
    methods: Vec<Method>,
    gc_by_generation: BTreeMap<u32, Gc>,
}

#[derive(Deserialize)]
struct Capture {
    replayed_events: u64,
    discarded_events_after_capacity: u64,
    discarded_gc_events_after_capacity: u64,
    reserved_events_outside_published_prefix: u64,
    thread_event_gaps: u64,
    unmatched_method_exits: u64,
    invalidated_method_frames: u64,
    open_method_frames: u64,
    unmatched_gc_ends: u64,
    repeated_gc_starts: u64,
    open_gc_pauses: u64,
    methods_without_metadata: u64,
}

#[derive(Deserialize)]
struct Method {
    assembly: String,
    signature: String,
    method_token: u32,
    completed_calls: u64,
    inclusive_elapsed_ns: u64,
    exclusive_elapsed_ns: u64,
    allocations: Allocations,
}

impl Method {
    fn identity(&self) -> (&str, &str, u32) {
        (&self.assembly, &self.signature, self.method_token)
    }
}

#[derive(Deserialize)]
struct Allocations {
    bytes: u64,
}

#[derive(Deserialize)]
struct Gc {
    completed_pauses: u64,
    total_pause_ns: u64,
    max_pause_ns: u64,
}

#[derive(Deserialize)]
struct MemoryReport {
    before_managed_entry: Memory,
    after_managed_return: Memory,
}

#[derive(Deserialize)]
struct Memory {
    private_commit_bytes: u64,
    working_set_bytes: u64,
    peak_working_set_bytes: u64,
}

pub(super) fn run(
    mono_path: &Path,
    tracy_path: &Path,
    tracy_timeline_path: Option<&Path>,
    memory_path: Option<&Path>,
    output: &mut impl Write,
) -> Result<()> {
    let mut mono: MonoReport = read_json(mono_path)?;
    ensure!(
        mono.capture.replayed_events > 0 && mono.methods.iter().any(|row| row.completed_calls > 0),
        "no completed Mono methods in {}",
        mono_path.display()
    );
    let tracy = tracy::read(tracy_path)?;
    let timeline = tracy_timeline_path.map(timeline::read).transpose()?;
    let memory: Option<MemoryReport> = memory_path.map(read_json).transpose()?;

    writeln!(output, "# Profile summary")?;
    writeln!(
        output,
        "\nEach table ranks elapsed durations from its own capture. Nested and concurrent intervals can overlap. Use the default inclusive CPU aggregate export for Tracy."
    )?;
    write_coverage(output, &mono.capture)?;

    mono.methods.sort_unstable_by(|a, b| {
        b.exclusive_elapsed_ns
            .cmp(&a.exclusive_elapsed_ns)
            .then_with(|| a.identity().cmp(&b.identity()))
    });
    writeln!(output, "\n## Mono methods by exclusive elapsed time\n")?;
    writeln!(output, "| Assembly | Method | Token | Completed calls | Exclusive ms | Inclusive ms | Allocated bytes |")?;
    writeln!(output, "| --- | --- | --- | ---: | ---: | ---: | ---: |")?;
    for method in mono
        .methods
        .iter()
        .filter(|method| method.completed_calls > 0)
        .take(TOP_ROWS)
    {
        writeln!(
            output,
            "| {} | {} | 0x{:08x} | {} | {} | {} | {} |",
            cell(&method.assembly),
            cell(&method.signature),
            method.method_token,
            method.completed_calls,
            milliseconds(method.exclusive_elapsed_ns.into()),
            milliseconds(method.inclusive_elapsed_ns.into()),
            method.allocations.bytes,
        )?;
    }

    write_zones(
        output,
        "Tracy native zones by inclusive elapsed time",
        &tracy.native,
    )?;
    write_zones(output, "Tracy scheduler wait zones", &tracy.waits)?;
    if let Some(timeline) = timeline {
        timeline.write(output)?;
    }

    writeln!(output, "\n## Mono GC pauses\n")?;
    writeln!(
        output,
        "| Generation | Completed pauses | Total ms | Max ms |"
    )?;
    writeln!(output, "| --- | ---: | ---: | ---: |")?;
    for (generation, stats) in mono.gc_by_generation {
        writeln!(
            output,
            "| {generation} | {} | {} | {} |",
            stats.completed_pauses,
            milliseconds(stats.total_pause_ns.into()),
            milliseconds(stats.max_pause_ns.into())
        )?;
    }

    if let Some(memory) = memory {
        write_memory(output, &memory)?;
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("read {}", path.display()))
}

fn write_coverage(output: &mut impl Write, capture: &Capture) -> Result<()> {
    writeln!(output, "\n## Mono capture coverage\n")?;
    for (label, count) in [
        ("Replayed events", capture.replayed_events),
        (
            "Dropped method and allocation events",
            capture.discarded_events_after_capacity,
        ),
        (
            "Dropped GC events",
            capture.discarded_gc_events_after_capacity,
        ),
        (
            "Reserved events outside published prefix",
            capture.reserved_events_outside_published_prefix,
        ),
        ("Thread event gaps", capture.thread_event_gaps),
        ("Unmatched method exits", capture.unmatched_method_exits),
        (
            "Invalidated method frames",
            capture.invalidated_method_frames,
        ),
        ("Methods without metadata", capture.methods_without_metadata),
        ("Unmatched GC ends", capture.unmatched_gc_ends),
        ("Repeated GC starts", capture.repeated_gc_starts),
        (
            "Method frames open at capture end",
            capture.open_method_frames,
        ),
        ("GC pauses open at capture end", capture.open_gc_pauses),
    ] {
        writeln!(output, "- {label}: {count}")?;
    }
    Ok(())
}

fn write_zones(output: &mut impl Write, title: &str, zones: &[tracy::Zone]) -> Result<()> {
    writeln!(output, "\n## {title}\n")?;
    if zones.is_empty() {
        writeln!(output, "No matching zones in the supplied capture.")?;
        return Ok(());
    }
    writeln!(output, "| Zone | Calls | Inclusive ms |")?;
    writeln!(output, "| --- | ---: | ---: |")?;
    for zone in zones.iter().take(TOP_ROWS) {
        writeln!(
            output,
            "| {} | {} | {} |",
            cell(&zone.name),
            zone.calls,
            milliseconds(zone.total_ns)
        )?;
    }
    Ok(())
}

fn write_memory(output: &mut impl Write, memory: &MemoryReport) -> Result<()> {
    let before = &memory.before_managed_entry;
    let after = &memory.after_managed_return;
    writeln!(output, "\n## Process memory\n")?;
    writeln!(
        output,
        "| Counter (bytes) | Before managed entry | After managed return | Change |"
    )?;
    writeln!(output, "| --- | ---: | ---: | ---: |")?;
    for (label, before, after) in [
        (
            "Private commit",
            before.private_commit_bytes,
            after.private_commit_bytes,
        ),
        (
            "Working set",
            before.working_set_bytes,
            after.working_set_bytes,
        ),
        (
            "Lifetime peak working set",
            before.peak_working_set_bytes,
            after.peak_working_set_bytes,
        ),
    ] {
        let delta = i128::from(after) - i128::from(before);
        writeln!(output, "| {label} | {before} | {after} | {delta:+} |")?;
    }
    Ok(())
}

fn milliseconds(ns: u128) -> String {
    format!("{}.{:03}", ns / 1_000_000, (ns / 1_000) % 1_000)
}

fn cell(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace('`', "&#96;")
        .replace(['\r', '\n'], " ")
}
