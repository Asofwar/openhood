use std::{
    fs,
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{ensure, Context, Result};
use oh_scriptcore::TraceEvent;
use oh_scripthost::{ManagedValue, ScriptHost};
use oh_sim::{
    clock::{GameClock, GameSpeed},
    interactions::InteractionScene,
};
use oh_tools::lot_data::demo::{courtyard, courtyard_navigation};

use super::native_stubs::{read_images, NATIVE_MODULES};

const BRIDGE: &str = "OpenHood.Compat.ManagedTaskBridge";

pub(super) struct InstalledInputs<'a> {
    pub game_dir: &'a Path,
    pub cecil: &'a Path,
    pub aliases: &'a Path,
}

pub(super) fn run(
    compat: &Path,
    library: &Path,
    installed: Option<InstalledInputs<'_>>,
    output: &mut impl Write,
) -> Result<()> {
    let mut host = ScriptHost::new()?;
    host.map_native_library("OpenHoodTaskBridge", library)?;
    let compat = fs::read(compat)?;
    if let Some(inputs) = installed {
        for module in NATIVE_MODULES {
            host.map_native_library(module, library)?;
        }
        host.load_legacy_assemblies_with_native_aliases(
            read_images(inputs.game_dir)?,
            &fs::read(inputs.cecil)?,
            &compat,
            fs::read(inputs.aliases)?,
        )?;
        installed_probe(&mut host, output)
    } else {
        host.load_assembly_from_memory(&compat)?;
        synthetic_probe(&mut host, output)
    }
}

fn synthetic_probe(host: &mut ScriptHost, output: &mut impl Write) -> Result<()> {
    const START_MINUTE: u64 = 1439;
    let nav = courtyard_navigation(&courtyard())?;
    let mut scene = InteractionScene::new(&[])?;
    scene.set_calendar(GameClock::new(START_MINUTE))?;
    let elapsed = |scene: &InteractionScene| {
        scene
            .calendar()
            .and_then(|clock| clock.elapsed_since_minute(START_MINUTE))
            .context("script probe game time is outside the supported range")
    };
    ensure!(
        host.invoke_static(BRIDGE, "StartSynthetic", &[])? == ManagedValue::Bool(true),
        "could not register the synthetic task fixture"
    );
    ensure!(host.advance_managed_tasks(elapsed(&scene)?)? == 3);
    for _ in 0..2 {
        scene.tick(&nav, oh_script::evaluate)?;
    }
    let unpaused = elapsed(&scene)?;
    ensure!(host.advance_managed_tasks(unpaused)? == 0);
    scene.calendar_mut().unwrap().set_speed(GameSpeed::Paused);
    scene.advance(&nav, Duration::from_millis(500), oh_script::evaluate)?;
    ensure!(elapsed(&scene)? == unpaused);
    scene.calendar_mut().unwrap().set_speed(GameSpeed::Fast);
    scene.tick(&nav, oh_script::evaluate)?;
    ensure!(host.advance_managed_tasks(elapsed(&scene)?)? == 4);
    scene.tick(&nav, oh_script::evaluate)?;
    ensure!(host.advance_managed_tasks(elapsed(&scene)?)? == 1);

    let snapshot = host.invoke_static(BRIDGE, "Snapshot", &[])?;
    let ManagedValue::Bytes(snapshot) = snapshot else {
        anyhow::bail!("expected a task trace");
    };
    let expected = b"0\t1024\tstart\n0\t2\tstart\n0\t1025\tstart\n2\t2\twake\n2\t1025\tfinish\n2\t1024\twake\n2\t1024\tfinish\n4\t2\tfinish\n";
    ensure!(
        snapshot == expected,
        "unexpected task order: {:?}",
        String::from_utf8_lossy(&snapshot)
    );
    output.write_all(&snapshot)?;
    writeln!(output, "Managed workers followed the simulation calendar through normal speed, pause, and fast speed.")?;
    Ok(())
}

fn installed_probe(host: &mut ScriptHost, output: &mut impl Write) -> Result<()> {
    let trace_path = std::env::var_os("OPENHOOD_NATIVE_TRACE")
        .map(PathBuf::from)
        .context("set OPENHOOD_NATIVE_TRACE to an installed task probe log path")?;
    let trace_start = match fs::metadata(&trace_path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error).context("inspect the task probe log"),
    };
    ensure!(
        host.invoke_static("OpenHood.Compat.TaskProbe", "StartInstalled", &[])?
            == ManagedValue::Bool(true),
        "the installed task did not acquire a scheduler ID"
    );
    ensure!(host.advance_managed_tasks(Duration::ZERO)? == 1);
    ensure!(host.advance_managed_tasks(Duration::from_secs(47))? == 0);
    ensure!(host.advance_managed_tasks(Duration::from_secs(48))? == 1);
    ensure!(host.advance_managed_tasks(Duration::from_secs(48))? == 0);

    let mut trace = BufReader::new(fs::File::open(trace_path).context("open the task probe log")?);
    trace.seek(SeekFrom::Start(trace_start))?;
    let mut registrations = 0;
    let mut sleep_threads = Vec::new();
    for line in trace.lines() {
        let event: TraceEvent = serde_json::from_str(&line?)?;
        if event.class != "ScriptCore.Simulator" {
            continue;
        }
        match event.function.as_str() {
            "Simulator_AddObjectImpl" => registrations += 1,
            "Simulator_SleepImpl" => {
                ensure!(event.arguments.first().and_then(|arg| arg.as_u64()) == Some(30));
                sleep_threads.push(event.thread);
            }
            _ => {}
        }
    }
    ensure!(
        registrations == 1,
        "expected one original Simulator.AddObject call"
    );
    ensure!(
        sleep_threads.len() == 2 && sleep_threads[0] == sleep_threads[1],
        "expected the installed task to sleep twice on the same worker"
    );
    writeln!(output, "Installed FinalizerTask registered during initialization, slept at tick 0, and resumed on its original worker at tick 30.")?;
    Ok(())
}
