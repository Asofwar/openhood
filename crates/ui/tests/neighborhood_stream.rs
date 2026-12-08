use std::{
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

use oh_ui::{
    lot_data::demo::courtyard,
    neighborhood::{demo, CityStream, StreamSettings},
};
use oh_world::neighborhood::{CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec};

const SETTINGS: StreamSettings = StreamSettings {
    radius: 0,
    workers: 1,
    budget_bytes: 96 * 1024,
};

fn neighborhood() -> anyhow::Result<Neighborhood> {
    Neighborhood::new(NeighborhoodSpec {
        version: 1,
        name: "Stream test".into(),
        cell_size: 48,
        cells: (0..3)
            .map(|x| CellSpec {
                coord: [x, 0],
                lots: vec![LotPlacement {
                    id: x as u32 + 1,
                    offset: [4, 4],
                    source: format!("courtyard-{x}"),
                }],
            })
            .collect(),
    })
}

#[test]
fn jump_discards_a_slow_result_and_failed_storage_retries_on_return() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let (entered, starts) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let release = Mutex::new(release);
    let mut stream = CityStream::new(
        neighborhood()?,
        directory.path(),
        SETTINGS,
        move |placement| {
            entered.send(placement.id)?;
            match placement.id {
                1 => {
                    release
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))?;
                }
                2 => anyhow::bail!("storage is unavailable"),
                _ => {}
            }
            Ok(courtyard())
        },
    )?;
    stream.update([8., 8.], &[])?;
    assert_eq!(starts.recv_timeout(Duration::from_secs(5))?, 1);
    stream.update([55., 8.], &[])?;
    assert_eq!(stream.metrics().requested_cells, 1);
    resume.send(())?;
    wait_for(|| {
        stream.update([55., 8.], &[]).expect("valid camera demand");
        stream.failure([1, 0]).is_some()
    });
    assert_eq!(stream.metrics().resident_bytes, 0);
    assert!(stream.ready([0, 0]).is_none());
    assert_eq!(starts.recv_timeout(Duration::from_secs(5))?, 2);

    stream.update([103., 8.], &[])?;
    wait_for(|| stream.ready([2, 0]).is_some());
    stream.update([103., 8.], &[])?;
    assert_eq!(starts.recv_timeout(Duration::from_secs(5))?, 3);
    assert_eq!(stream.metrics().ready_cells, 1);
    assert!(stream.visible_wait([2, 0]).is_some());
    assert!(stream.visible_wait([0, 0]).is_none());
    stream.update([55., 8.], &[])?;
    assert_eq!(starts.recv_timeout(Duration::from_secs(5))?, 2);
    Ok(())
}

#[test]
fn active_lots_stay_resident_and_an_edit_survives_unload_and_restart() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut stream = CityStream::new(neighborhood()?, directory.path(), SETTINGS, |_| {
        Ok(courtyard())
    })?;
    stream.update([8., 8.], &[])?;
    wait_for(|| stream.ready([0, 0]).is_some());
    let mut lot = stream.ready([0, 0]).unwrap().lots[0].spec.clone();
    lot.materials[0].color = [120, 35, 60, 255];
    stream.save_lot(1, lot.clone())?;
    stream.update([103., 8.], &[1])?;
    wait_for(|| stream.ready([0, 0]).is_some() && stream.ready([2, 0]).is_some());
    assert_eq!(stream.ready([0, 0]).unwrap().lots[0].spec, lot);
    assert!(stream.metrics().resident_bytes <= SETTINGS.budget_bytes);
    stream.update([103., 8.], &[])?;
    assert!(stream.ready([0, 0]).is_none());
    stream.update([8., 8.], &[])?;
    wait_for(|| stream.ready([0, 0]).is_some());
    assert_eq!(stream.ready([0, 0]).unwrap().lots[0].spec, lot);
    drop(stream);

    let mut restarted = CityStream::new(neighborhood()?, directory.path(), SETTINGS, |_| {
        Ok(courtyard())
    })?;
    restarted.update([8., 8.], &[])?;
    wait_for(|| restarted.ready([0, 0]).is_some());
    assert_eq!(restarted.ready([0, 0]).unwrap().lots[0].spec, lot);
    Ok(())
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "cell request timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn cedar_landing_uses_twenty_valid_lot_sources() -> anyhow::Result<()> {
    let city = demo::cedar_landing()?;
    let lots: Vec<_> = city.cells().flat_map(|cell| &cell.lots).collect();
    assert_eq!(lots.len(), 20);
    assert_eq!(city.lot(demo::HOME_LOT).unwrap().1.source, "courtyard");
    for lot in lots {
        demo::load_lot(lot)?.validate()?;
    }
    Ok(())
}

#[test]
fn a_cell_larger_than_the_resident_limit_is_rejected() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let settings = StreamSettings {
        budget_bytes: 16,
        ..SETTINGS
    };
    let mut stream = CityStream::new(neighborhood()?, directory.path(), settings, |_| {
        Ok(courtyard())
    })?;
    stream.update([8., 8.], &[])?;
    wait_for(|| stream.failure([0, 0]).is_some());
    assert!(stream.failure([0, 0]).unwrap().contains("budget"));
    assert_eq!(stream.metrics().resident_bytes, 0);
    Ok(())
}

#[test]
fn cedar_landing_can_cross_and_revisit_districts_within_budget() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let settings = StreamSettings {
        radius: 1,
        workers: 2,
        budget_bytes: 4 * 1024 * 1024,
    };
    let mut stream = CityStream::new(
        demo::cedar_landing()?,
        directory.path(),
        settings,
        demo::load_lot,
    )?;
    let route = (0..=4)
        .chain((0..4).rev())
        .map(|column| [8. + 38. * f64::from(column), 52.]);
    for eye in route {
        stream.update(eye, &[demo::HOME_LOT])?;
        let mut expected = stream.neighborhood().nearby(eye, settings.radius);
        if !expected.contains(&[0, 0]) {
            expected.push([0, 0]);
        }
        expected.sort_unstable();
        wait_for(|| expected.iter().all(|&coord| stream.ready(coord).is_some()));
        assert_eq!(stream.requested().collect::<Vec<_>>(), expected);
        assert!(stream.metrics().resident_bytes <= settings.budget_bytes);
    }
    Ok(())
}
