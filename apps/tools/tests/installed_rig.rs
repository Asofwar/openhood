use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::{ensure, Context, Result};
use glam::Mat4;
use oh_anim::Skeleton;
use oh_assets::cas_catalog;
use oh_dbpf::Tgi;
use oh_formats::{casp, geom, rig, sim_presets, types};
use oh_vfs::{GameInstall, Vfs};

const ADULT_RIG: Tgi = Tgi {
    type_id: types::RIG,
    group: 0,
    instance: 0xd057_fcc5_34c1_bcbb,
};
const ADULT_OUTFIT: Tgi = Tgi {
    type_id: types::SIMO,
    group: 0,
    instance: 0x0578_e881_f11e_6901,
};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_rigs_report_bone_table_coverage_and_adult_skin_binding() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut decoded = BTreeMap::new();
    let mut rejected = BTreeMap::new();
    for entry in vfs.iter_type(types::RIG) {
        let label = match vfs.read(&entry) {
            Ok(data) => match rig::parse(&data) {
                Ok(parsed) => {
                    *decoded
                        .entry((parsed.major, parsed.minor))
                        .or_insert(0usize) += 1;
                    continue;
                }
                Err(rig::Error::LegacyGranny) => "legacy Granny container",
                Err(rig::Error::GrannyData(_)) => "invalid Granny rig data",
                Err(rig::Error::GrannyCompression(_)) => "unsupported Granny compression",
                Err(rig::Error::LegacyWrapper) => "legacy rig wrapper",
                Err(rig::Error::Version(_)) => "unsupported major version",
                Err(rig::Error::Minor { .. }) => "unsupported minor version",
                Err(rig::Error::Truncated(_)) => "truncated skeleton fields",
                Err(rig::Error::Name(_)) => "invalid UTF-8 name",
                Err(rig::Error::Parent { .. }) => "invalid parent index",
                Err(rig::Error::Transform(_)) => "invalid local transform",
            },
            Err(_) => "VFS read failure",
        };
        *rejected.entry(label).or_insert(0usize) += 1;
    }
    let total = vfs.iter_type(types::RIG).count();
    println!("RIG keys: {total}; decoded by (major, minor): {decoded:?}; rejected: {rejected:?}");
    assert_eq!(
        total,
        decoded.values().sum::<usize>() + rejected.values().sum::<usize>()
    );

    let bytes = vfs.read(&vfs.get(&ADULT_RIG).context("adult RIG missing")?)?;
    let skeleton = Skeleton::from_rig(&rig::parse(&bytes)?)?;
    let pose = skeleton.rest_pose()?;
    assert!(pose
        .skinning()
        .iter()
        .all(|matrix| matrix.abs_diff_eq(Mat4::IDENTITY, 0.0001)));
    let meshes = adult_outfit_geometry(&vfs)?;
    let mut hashes = BTreeSet::new();
    let mut controllers = BTreeSet::new();
    for key in &meshes {
        let bytes = vfs.read(
            &vfs.get(key)
                .with_context(|| format!("missing GEOM {key}"))?,
        )?;
        let mesh = geom::parse(&bytes).with_context(|| format!("invalid GEOM {key}"))?;
        assert!(mesh.has_geometry(), "empty GEOM {key}");
        controllers.extend(mesh.skin_controller);
        for hash in mesh.bone_hashes {
            assert!(
                skeleton.slot(hash).is_some(),
                "GEOM {key} refers to missing bone {hash:08X}"
            );
            hashes.insert(hash);
        }
    }
    ensure!(!hashes.is_empty(), "outfit has no skinning palette");
    println!(
        "RIG {ADULT_RIG}: {} bones; SIMO {ADULT_OUTFIT}: {} meshes, {} distinct bone hashes, {} skin controller keys",
        skeleton.joints().len(),
        meshes.len(),
        hashes.len(),
        controllers.len()
    );
    Ok(())
}

fn adult_outfit_geometry(vfs: &Vfs) -> Result<BTreeSet<Tgi>> {
    const ADULT: u32 = 0x20;
    const SPECIES_MASK: u32 = 0xcf00;
    const EXPLICIT_HUMAN: u32 = 0x0100;
    let bytes = vfs.read(
        &vfs.get(&ADULT_OUTFIT)
            .context("base-game adult SIMO missing")?,
    )?;
    let outfit = sim_presets::parse_simo(&bytes)?;
    let mut keys: BTreeSet<_> = outfit
        .parts
        .into_iter()
        .filter_map(|slot| slot.key)
        .collect();
    let mut categories = BTreeSet::new();
    let mut meshes = BTreeSet::new();
    for entry in cas_catalog::parts(vfs) {
        let key = entry.key;
        if !keys.remove(&key) {
            continue;
        }
        let summary = entry
            .result
            .with_context(|| format!("invalid CASP {key}"))?;
        let bytes = vfs.read(&vfs.get(&key).context("outfit CASP missing")?)?;
        let part = casp::parse(&bytes)?;
        ensure!(
            part.applicability & ADULT != 0
                && matches!(part.applicability & SPECIES_MASK, 0 | EXPLICIT_HUMAN),
            "CASP {key} does not apply to adult humans"
        );
        ensure!(
            summary.visual_errors == 0
                && !summary
                    .unresolved
                    .iter()
                    .any(|link| link.role == casp::Role::Visual)
                && summary.geometry.iter().all(|link| link.available),
            "CASP {key} has unresolved geometry"
        );
        if !summary.geometry.is_empty() {
            categories.insert(part.category.0);
            meshes.extend(summary.geometry.iter().map(|link| link.key));
        }
        if keys.is_empty() {
            break;
        }
    }
    ensure!(keys.is_empty(), "missing outfit parts: {keys:?}");
    // Require face, hair, shoes, and either a full-body garment or a top and bottom.
    ensure!(
        [1, 3, 7]
            .iter()
            .all(|category| categories.contains(category))
            && (categories.contains(&4) || (categories.contains(&5) && categories.contains(&6))),
        "incomplete adult outfit"
    );
    Ok(meshes)
}
