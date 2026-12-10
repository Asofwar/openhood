use std::io::Write;

use assert_cmd::Command;
use predicates::prelude::*;

fn inspect() -> Command {
    Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
}

#[test]
fn reports_frequencies_and_keeps_first_calls_in_trace_order() {
    let mut trace = tempfile::NamedTempFile::new().unwrap();
    trace
        .write_all(
            br#"{"elapsed_ns":9,"thread":"worker","class":"Test","function":"Later","arguments":[1]}
{"elapsed_ns":3,"thread":"main","class":"Test","function":"First","arguments":["fixture"]}
{"elapsed_ns":11,"thread":"main","class":"Test","function":"First","arguments":[]}
"#,
        )
        .unwrap();
    trace.flush().unwrap();

    inspect()
        .arg("trace-stats")
        .arg(trace.path())
        .args(["--first", "2"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Calls: 3\nCount\tClass\tFunction\n2\tTest\tFirst\n1\tTest\tLater\n",
        ))
        .stdout(predicate::str::contains(
            "9\tworker\tTest\tLater\t[1]\n3\tmain\tTest\tFirst\t[\"fixture\"]\n",
        ))
        .stdout(predicate::str::contains("11\tmain").not());
}

#[test]
fn reports_the_line_of_an_invalid_record() {
    let mut trace = tempfile::NamedTempFile::new().unwrap();
    trace
        .write_all(
            br#"{"elapsed_ns":1,"thread":"main","class":"Test","function":"Probe","arguments":[]}
not JSON
"#,
        )
        .unwrap();
    trace.flush().unwrap();

    inspect()
        .arg("trace-stats")
        .arg(trace.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("line 2"));
}
