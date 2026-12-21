//! Named steps of a meteor strike and the deaths it causes. They are written
//! under `OPENHOOD_QUERY_TRACE` and change no answer.
use super::{sacs::query_trace, READERS};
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

/// The meteor shadow appears with the meteor and goes when its impact ends.
pub(super) fn shadow(object: u64, kind: u32) {
    if !query_trace() {
        return;
    }
    let Some(sims) = strike(object, kind == 0) else {
        return;
    };
    let step = if kind == 0 { "impact" } else { "created" };
    let lot = super::object_lot_id(object);
    let sims = sims
        .into_iter()
        .map(|(sim, distance)| (sim, distance, super::object_lot_id(sim)));
    eprintln!("{}", strike_line(step, object, lot, sims));
}

/// The Sims around the object, unless the object must already carry the shadow
/// and does not.
fn strike(object: u64, ending: bool) -> Option<Vec<(u64, f32)>> {
    let agents: Vec<u64> = super::STEERING_FLAGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .copied()
        .collect();
    let readers = READERS.lock().ok()?;
    let world = &readers.active.as_ref()?.world;
    if ending
        && !world
            .model_draw_state(object)?
            .visual_overrides
            .contains_key(&oh_world::native_objects::appearance::METEOR_SHADOW)
    {
        return None;
    }
    let at = |guid| world.world_pose(guid).map(|pose| pose.position);
    let centre = at(object);
    Some(
        agents
            .into_iter()
            .filter_map(|sim| {
                let distance = centre?
                    .iter()
                    .zip(at(sim)?)
                    .map(|(a, b)| (a - b) * (a - b))
                    .sum::<f32>()
                    .sqrt();
                (distance <= REACH).then_some((sim, distance))
            })
            .collect(),
    )
}

fn strike_line(
    step: &str,
    object: u64,
    lot: u64,
    sims: impl Iterator<Item = (u64, f32, u64)>,
) -> String {
    let sims: Vec<String> = sims
        .map(|(sim, distance, lot)| format!("{sim:016X}@{distance:.2}/{lot:016X}"))
        .collect();
    format!(
        "METEOR_TRACE step={step} object={object:016X} lot={lot:016X} sims=[{}]",
        sims.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strike_names_each_sim_with_its_distance_and_lot() {
        assert_eq!(
            strike_line("impact", 1, 2, [(3, 3.456, 4), (5, 10., 6)].into_iter()),
            "METEOR_TRACE step=impact object=0000000000000001 lot=0000000000000002 \
             sims=[0000000000000003@3.46/0000000000000004,0000000000000005@10.00/0000000000000006]"
        );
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
