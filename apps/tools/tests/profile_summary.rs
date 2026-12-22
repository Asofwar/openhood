use std::fs;

use assert_cmd::Command;
use serde_json::json;

#[test]
fn ranks_elapsed_times_and_keeps_scheduler_waits_separate() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let mono = directory.path().join("mono.json");
    let tracy = directory.path().join("tracy.csv");
    let memory = directory.path().join("memory.json");
    let methods: Vec<_> = (0..32)
        .map(|index| {
            json!({
                "assembly": "Fixture",
                "signature": format!("Probe::Method{index:02}"),
                "method_token": 0x0600_0000 + index,
                "completed_calls": 1,
                "inclusive_elapsed_ns": (100 - index) * 1_000_000,
                "exclusive_elapsed_ns": index * 1_000_000,
                "allocations": {"bytes": 64}
            })
        })
        .collect();
    let profile = json!({
        "capture": {
            "replayed_events": 71,
            "discarded_events_after_capacity": 7,
            "discarded_gc_events_after_capacity": 0,
            "reserved_events_outside_published_prefix": 0,
            "thread_event_gaps": 0,
            "unmatched_method_exits": 0,
            "invalidated_method_frames": 0,
            "open_method_frames": 3,
            "unmatched_gc_ends": 0,
            "repeated_gc_starts": 0,
            "open_gc_pauses": 0,
            "methods_without_metadata": 0
        },
        "methods": methods,
        "gc_by_generation": {"0": {"completed_pauses": 1, "total_pause_ns": 500_000, "max_pause_ns": 500_000}}
    });
    fs::write(&mono, profile.to_string())?;
    fs::write(
        &tracy,
        "name|src_file|src_line|total_ns|total_perc|counts|mean_ns|min_ns|max_ns|std_ns\n\
         oh-scriptcore::Probe|source,one.rs|1|2000000|20|2|1000000|1000000|1000000|0\n\
         oh-scriptcore::Probe|source.rs|8|3000000|30|3|1000000|1000000|1000000|0\n\
         oh-scripthost::worker_permit_wait|source.rs|9|8000000|80|1|8000000|8000000|8000000|0\n",
    )?;
    let samples = json!({
        "before_managed_entry": {"private_commit_bytes": 100, "working_set_bytes": 70, "peak_working_set_bytes": 120},
        "after_managed_return": {"private_commit_bytes": 90, "working_set_bytes": 80, "peak_working_set_bytes": 120}
    });
    fs::write(&memory, samples.to_string())?;

    let mut command = Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"));
    command
        .args(["profile-summary", "--mono"])
        .arg(&mono)
        .arg("--tracy")
        .arg(&tracy)
        .arg("--memory")
        .arg(&memory);
    let report = command.assert().success();
    let output = std::str::from_utf8(&report.get_output().stdout)?;
    let methods: Vec<_> = output
        .lines()
        .filter(|line| line.starts_with("| Fixture |"))
        .collect();
    assert_eq!(methods.len(), 30);
    assert_eq!(
        methods[0],
        "| Fixture | Probe::Method31 | 0x0600001f | 1 | 31.000 | 69.000 | 64 |"
    );
    assert!(methods[29].contains("| Probe::Method02 |"));

    let (before_waits, waits) = output.split_once("## Tracy scheduler wait zones").unwrap();
    assert!(before_waits.contains("| oh-scriptcore::Probe | 5 | 5.000 |"));
    assert!(!before_waits.contains("worker_permit_wait"));
    assert!(waits.contains("| oh-scripthost::worker_permit_wait | 1 | 8.000 |"));
    assert!(output.contains("- Dropped method and allocation events: 7"));
    assert!(output.contains("- Method frames open at capture end: 3"));
    assert!(output.contains("Top 5 of 32 methods: 29.23%"));
    assert!(output.contains("Top 10 of 32 methods: 53.43%"));
    assert!(output.contains("Method capture is incomplete."));
    assert!(output.contains("| 0 | 1 | 0.500 | 0.500 |"));
    assert!(output.contains("| Private commit | 100 | 90 | -10 |"));
    assert!(!output.contains("## Tracy workload timeline"));

    let timeline = directory.path().join("timeline.csv");
    fs::write(
        &timeline,
        "name|src_file|src_line|ns_since_start|exec_time_ns|thread|value\n\
         oh-scriptcore::profile_workload|source.rs|1|0|10000000|2|\n\
         oh-scriptcore::Probe|source.rs|8|2000000|4000000|2|\n\
         oh-scripthost::managed_frame_enter|source.rs|1|1000000|100000|2|\n\
         oh-scripthost::managed_frame_leave|source.rs|1|9000000|100000|2|\n\
         oh-scripthost::driver_idle_wait|source.rs|9|4000000|4000000|2|\n",
    )?;
    let report = command
        .arg("--tracy-timeline")
        .arg(&timeline)
        .assert()
        .success();
    let output = std::str::from_utf8(&report.get_output().stdout)?;
    assert!(output.contains("## Tracy workload timeline"));
    assert!(output.contains("Managed frame pairs in the window: 1."));
    assert!(output.contains(
        "| 2 (driver) | 2.000 ms (20.00%) | 2.000 ms (20.00%) | 4.000 ms (40.00%) | 2.000 ms (20.00%) |"
    ));

    let window = directory.path().join("saved-profile.json");
    let mut fixture = json!({
        "target_ticks": 112500,
        "elapsed_ticks": 112503,
        "elapsed_wall_ns": 2_500_000,
        "before_workload": samples["before_managed_entry"],
        "after_workload": samples["after_managed_return"],
    });
    fs::write(&window, fixture.to_string())?;
    let mut saved = Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"));
    saved
        .args(["profile-summary", "--mono"])
        .arg(&mono)
        .arg("--tracy")
        .arg(&tracy)
        .arg("--saved-window")
        .arg(&window);
    let report = saved.assert().success();
    let output = std::str::from_utf8(&report.get_output().stdout)?;
    assert!(output.contains("Target simulation ticks: 112500"));
    assert!(output.contains("Observed simulation ticks: 112503"));
    assert!(output.contains("Workload wall time: 2.500 ms"));
    assert!(output.contains("Dialogs switched off: not recorded"));
    assert!(output.contains("Before saved workload | After saved workload"));
    assert!(output.contains("| Working set | 70 | 80 | +10 |"));

    for (off, line) in [
        (false, "Dialogs switched off: no"),
        (
            true,
            "Dialogs switched off: yes, opportunities and invitations were declined",
        ),
    ] {
        fixture["dialogs_off"] = json!(off);
        fs::write(&window, fixture.to_string())?;
        let report = saved.assert().success();
        assert!(std::str::from_utf8(&report.get_output().stdout)?.contains(line));
    }

    fixture["elapsed_ticks"] = json!(112499);
    fs::write(&window, fixture.to_string())?;
    assert!(
        String::from_utf8_lossy(&saved.assert().failure().get_output().stderr)
            .contains("saved workload did not complete its profiling window")
    );
    assert!(saved
        .arg("--memory")
        .arg(&memory)
        .assert()
        .failure()
        .get_output()
        .stdout
        .is_empty());
    Ok(())
}
