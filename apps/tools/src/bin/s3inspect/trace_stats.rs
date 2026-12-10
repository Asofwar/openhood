use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
};

use anyhow::{Context, Result};
use oh_scriptcore::TraceEvent;

pub(super) fn run(path: &Path, first: usize, output: &mut impl Write) -> Result<()> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut initial = Vec::new();
    let mut frequencies = BTreeMap::new();
    let mut total = 0_u64;

    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line =
            line.with_context(|| format!("cannot read {} line {}", path.display(), index + 1))?;
        let event: TraceEvent = serde_json::from_str(&line).with_context(|| {
            format!(
                "invalid trace event in {} line {}",
                path.display(),
                index + 1
            )
        })?;
        let key = (event.class.clone(), event.function.clone());
        *frequencies.entry(key).or_insert(0_u64) += 1;
        total += 1;
        if initial.len() < first {
            initial.push(event);
        }
    }

    let mut frequencies: Vec<_> = frequencies.into_iter().collect();
    frequencies.sort_unstable_by(|(left_key, left_count), (right_key, right_count)| {
        right_count
            .cmp(left_count)
            .then_with(|| left_key.cmp(right_key))
    });
    writeln!(output, "Calls: {total}")?;
    writeln!(output, "Count\tClass\tFunction")?;
    for ((class, function), count) in frequencies {
        writeln!(
            output,
            "{count}\t{}\t{}",
            class.escape_debug(),
            function.escape_debug()
        )?;
    }
    writeln!(output, "First calls: {}", initial.len())?;
    writeln!(output, "Elapsed ns\tThread\tClass\tFunction\tArguments")?;
    for event in initial {
        writeln!(
            output,
            "{}\t{}\t{}\t{}\t{}",
            event.elapsed_ns,
            event.thread.escape_debug(),
            event.class.escape_debug(),
            event.function.escape_debug(),
            serde_json::to_string(&event.arguments)?,
        )?;
    }
    Ok(())
}
