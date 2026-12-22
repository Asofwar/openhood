//! Named steps of a meteor strike and the deaths it causes. They are written
//! under `OPENHOOD_QUERY_TRACE` and change no answer.
use super::{sacs::query_trace, Reader, READERS};
use oh_dbpf::Tgi;

/// The reach of the reported Sims, wider than the crater and the blast zone.
const REACH: f32 = 20.;

/// The state machines a meteor starts, by resource instance.
const GRAPHS: [(&str, u64); 3] = [
    ("meteorite", 0xbdaf_1763_89a4_01c3),
    ("DeathTypes", 0x1b2a_7b5e_6127_32e8),
    ("DeathSequence", 0xbb78_7c50_667a_9366),
];

fn graph_name(instance: u64) -> Option<&'static str> {
    GRAPHS
        .iter()
        .find_map(|&(name, hash)| (hash == instance).then_some(name))
}

/// A Sim began to react to a meteor, began to die, or the reaper began.
pub(super) fn graph(host: u64, key: Tgi) {
    if let Some(name) = query_trace().then(|| graph_name(key.instance)).flatten() {
        eprintln!("METEOR_TRACE step=graph name={name} object={host:016X}");
    }
}

/// The shadow appears with the meteor and goes in the last step of its impact.
pub(super) fn shadow(object: u64, kind: u32) {
    step(object, if kind == 0 { "end" } else { "created" });
}

/// The impact hides the whole meteor right before it looks for its victims.
/// Until then it only gives up its footprint.
pub(super) fn hidden(object: u64, flags: u32) {
    if flags == u32::MAX {
        step(object, "impact");
    }
}

fn step(object: u64, step: &str) {
    if !query_trace() {
        return;
    }
    let agents: Vec<u64> = super::STEERING_FLAGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .copied()
        .collect();
    let Ok(readers) = READERS.lock() else {
        return;
    };
    if let Some(line) = readers
        .active
        .as_ref()
        .and_then(|reader| describe(reader, object, step, &agents))
    {
        eprintln!("{line}");
    }
}

/// Reads the shared reader only: a trace must not record a refusal, because
/// a refused call can end the run.
fn describe(reader: &Reader, object: u64, step: &str, agents: &[u64]) -> Option<String> {
    let class = reader
        .dynamic
        .get(&object)
        .and_then(|d| d.script.as_ref())
        .map(|script| &script.class_name)
        .or_else(|| reader.components.get(&object)?.script_class.as_ref())?;
    let kind = strike_kind(class)?;
    let lot = |guid| {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let fields = reader.location_fields(object, object.location?)?;
        Some(fields.lot)
    };
    let at = |guid| reader.world.world_pose(guid).map(|pose| pose.position);
    let centre = at(object);
    let sims = agents.iter().filter_map(|&sim| {
        let distance = centre?
            .iter()
            .zip(at(sim)?)
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f32>()
            .sqrt();
        (distance <= REACH).then(|| (sim, distance, lot(sim)))
    });
    Some(strike_line(step, kind, object, lot(object), sims))
}

/// Only the Ambitions meteor kills. The shower of Into the Future moves the
/// Sims out of its crater.
fn strike_kind(class: &str) -> Option<&'static str> {
    match class.split(',').next()?.trim() {
        "Sims3.Gameplay.Objects.Miscellaneous.Meteor" => Some("meteor"),
        "Sims3.Gameplay.Objects.Miscellaneous.MeteorShower" => Some("shower"),
        _ => None,
    }
}

fn strike_line(
    step: &str,
    kind: &str,
    object: u64,
    lot: Option<u64>,
    sims: impl Iterator<Item = (u64, f32, Option<u64>)>,
) -> String {
    let lot_name = |lot: Option<u64>| lot.map_or_else(|| "?".into(), |lot| format!("{lot:016X}"));
    let sims: Vec<String> = sims
        .map(|(sim, distance, lot)| format!("{sim:016X}@{distance:.2}/{}", lot_name(lot)))
        .collect();
    format!(
        "METEOR_TRACE step={step} kind={kind} object={object:016X} lot={} sims=[{}]",
        lot_name(lot),
        sims.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strike_names_each_sim_with_its_distance_and_lot() {
        assert_eq!(
            strike_line(
                "impact",
                "meteor",
                1,
                Some(2),
                [(3, 3.456, Some(4)), (5, 10., None)].into_iter()
            ),
            "METEOR_TRACE step=impact kind=meteor object=0000000000000001 lot=0000000000000002 \
             sims=[0000000000000003@3.46/0000000000000004,0000000000000005@10.00/?]"
        );
    }

    /// Both objects are placed, but nothing resolved their lot.
    #[test]
    fn an_unresolved_lot_is_printed_and_not_refused() -> anyhow::Result<()> {
        use super::super::{object_lot_id, slot_links, NativeObjects, SavedNativeReader};
        let _fixture = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let placed = |guid| {
            let mut object = slot_links::tests::object(guid, None);
            object.location.as_mut().unwrap().level = 0;
            object
        };
        let world = NativeObjects::from_saved([placed(1), placed(7)])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
        let trace = |class: &str| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.components.entry(1).or_default().script_class = Some(class.into());
            describe(reader, 1, "impact", &[7])
        };
        assert_eq!(
            trace("Sims3.Gameplay.Objects.Miscellaneous.Meteor").as_deref(),
            Some(
                "METEOR_TRACE step=impact kind=meteor object=0000000000000001 lot=? \
                 sims=[0000000000000007@0.00/?]"
            )
        );
        assert!(trace("Sims3.Gameplay.Objects.Miscellaneous.MeteorShower")
            .is_some_and(|line| line.contains(" kind=shower ")));
        assert_eq!(trace("Sims3.Gameplay.Objects.Rock"), None);
        assert!(mounted.unsupported_calls()?.is_empty());
        // The game's own question about the same object is a refusal.
        object_lot_id(1);
        assert!(!mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game"]
    fn installed_graphs_carry_the_traced_instances() {
        let vfs = crate::resources::player_vfs().unwrap();
        for (name, instance) in GRAPHS {
            let key = Tgi {
                type_id: 0x02d5_df13,
                group: 0,
                instance,
            };
            assert!(vfs.get(&key).is_some(), "{name}");
        }
    }
}
