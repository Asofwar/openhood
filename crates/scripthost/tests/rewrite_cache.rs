//! Loads the user's installation with and without the cache of rewritten assemblies.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::{ensure, Context, Result};
use oh_scripthost::{read_legacy_install, RewriteCacheUse, ScriptHost};

const CACHE: &str = "OPENHOOD_REWRITE_CACHE";
const CHILD: &str = "OPENHOOD_TEST_LOAD_CHILD";

fn path(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .with_context(|| format!("set {name}"))
}

/// One start: everything the game does before its managed boot, without the native library.
#[test]
#[ignore = "started by rewritten_assemblies_come_from_the_cache_at_the_next_start"]
fn load_child() -> Result<()> {
    if std::env::var_os(CHILD).is_none() {
        return Ok(());
    }
    let input = |name| path(name).and_then(|path| fs::read(path).context(name));
    let cecil = input("OPENHOOD_MONO_CECIL")?;
    let compat = input("OPENHOOD_MONO_COMPAT")?;
    let aliases = input("OPENHOOD_NATIVE_ALIASES")?;
    let images = read_legacy_install(&path("OPENHOOD_GAME_DIR")?, None)?;
    let mut host = ScriptHost::new()?;
    let start = Instant::now();
    let report =
        host.load_legacy_assemblies_with_native_aliases(images, &cecil, &compat, aliases)?;
    println!(
        "\nLOAD {:?} {} {} {} {}",
        report.rewrite_cache,
        report.application_images,
        report.resolved_assembly_references,
        report.resolved_compatibility_references,
        start.elapsed().as_millis()
    );
    Ok(())
}

/// Mono lives once per process, so every start is a process of its own.
fn load(cache: &Path) -> Result<(String, String, u64)> {
    let output = Command::new(std::env::current_exe()?)
        .args(["load_child", "--exact", "--ignored", "--nocapture"])
        .env(CHILD, "1")
        .env(CACHE, cache)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    ensure!(
        output.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("LOAD "))
        .with_context(|| format!("no report in {text}"))?;
    let (rest, millis) = line.rsplit_once(' ').context("malformed report")?;
    let (cache, counts) = rest.split_once(' ').context("malformed report")?;
    Ok((cache.to_owned(), counts.to_owned(), millis.parse()?))
}

#[test]
#[ignore = "requires the installed game, Mono, the locally built oh-compat and its native aliases"]
fn rewritten_assemblies_come_from_the_cache_at_the_next_start() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let cache = directory.path().join("rewritten");
    let mut first = None;
    for round in 0..4 {
        let (used, counts, without) = load(Path::new("off"))?;
        assert_eq!(used, format!("{:?}", RewriteCacheUse::Off));
        let (used, cached, with) = load(&cache)?;
        let expected = if round == 0 {
            RewriteCacheUse::Stored
        } else {
            RewriteCacheUse::Hit
        };
        assert_eq!(used, format!("{expected:?}"));
        assert_eq!(cached, counts, "both ways load the same");
        println!("round {round}: {without} ms without the cache, {with} ms {used}");
        first.get_or_insert(counts);
    }
    let entries: Vec<_> = fs::read_dir(&cache)?.collect::<Result<_, _>>()?;
    assert_eq!(entries.len(), 1);
    println!("one entry of {} bytes", entries[0].metadata()?.len());

    // A torn entry costs one rewrite and is replaced.
    let entry = entries[0].path();
    let length = fs::metadata(&entry)?.len();
    fs::File::options()
        .write(true)
        .open(&entry)?
        .set_len(length / 2)?;
    for expected in [RewriteCacheUse::Stored, RewriteCacheUse::Hit] {
        let (used, counts, _) = load(&cache)?;
        assert_eq!(used, format!("{expected:?}"));
        assert_eq!(Some(counts), first);
    }
    Ok(())
}
