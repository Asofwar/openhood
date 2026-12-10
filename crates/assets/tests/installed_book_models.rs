use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires the installed book catalog in OPENHOOD_GAME_DIR"]
fn dynamic_books_use_catalog_visual_components() -> Result<()> {
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game dir")?);
    let install = GameInstall::discover(&game)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let read = |key| -> Result<_> { vfs.read(&vfs.get(&key).with_context(|| format!("{key}"))?) };
    let catalog = read(Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 3291,
    })?;
    let objk = read(objd::parse(&catalog)?.model_link.context("shelf OBJK")?)?;
    let visual = objd::parse_objk(&objk)?.context("shelf VPXY")?;
    let refs = objd::parse_vpxy(&read(visual)?)?;
    let model = refs
        .iter()
        .find(|m| m.type_id == types::MODL)
        .context("shelf MODL")?;
    {
        let bytes = read(*model)?;
        let graph = oh_formats::rcol::parse(&bytes)?;
        for lod in graph.lods()? {
            let bytes;
            let external;
            let child = if graph.chunks.iter().any(|c| c.tgi == lod.target) {
                &graph
            } else {
                bytes = read(lod.target)?;
                external = oh_formats::rcol::parse(&bytes)?;
                &external
            };
            let states = child.geometry_variants()?;
            child.material_variants()?;
            assert!(!child.base_geometry_for(lod.target)?.is_empty());
            assert!(states.iter().all(|s| s.lod == lod.target && s.group == 0));
            let expected = match lod.id {
                0 => vec![966, 888, 1032],
                1 => vec![780, 690, 840],
                65536 | 65537 => vec![],
                other => anyhow::bail!("unexpected shelf LOD {other}"),
            };
            assert_eq!(
                states.iter().map(|v| v.indices.len()).collect::<Vec<_>>(),
                expected
            );
        }
    }
    for instance in [0x3a6, 0x3d3, 0x9af] {
        let catalog = read(Tgi {
            type_id: types::OBJD,
            group: 0,
            instance,
        })?;
        let objk = read(objd::parse(&catalog)?.model_link.context("OBJK")?)?;
        assert!(objd::objk_has_component(&objk, 0x2954_E734)?);
        assert!(!objd::objk_has_component(&objk, 0x50B3_D17C)?);
        let visual = objd::parse_objk(&objk)?.context("VPXY")?;
        let refs = objd::parse_vpxy_references(&read(visual)?)?;
        let model = refs
            .iter()
            .find(|r| r.key.type_id == types::MODL)
            .context("MODL")?;
        let bytes = read(model.key)?;
        let graph = oh_formats::rcol::parse(&bytes)?;
        let variants = graph.material_variants()?;
        let geometry = graph.geometry_variants()?;
        for name in [
            "BookLargeThick",
            "BookMediumThick",
            "BookMediumThin",
            "BookSmallThin",
        ] {
            let hash = name.bytes().fold(0x811c9dc5u32, |h, b| {
                h.wrapping_mul(0x01000193) ^ u32::from(b.to_ascii_lowercase())
            });
            assert!(geometry
                .iter()
                .any(|v| v.name == hash && !v.indices.is_empty()));
        }
        for name in [
            "bookBiography",
            "bookFantasy",
            "bookChildrens",
            "bookCookingSkLvl1",
            "bookHandinessSkLvl1",
            "bookLogicSkLvl1",
            "bookToddlerWords",
        ] {
            let hash = name.bytes().fold(0x811c9dc5u32, |h, b| {
                h.wrapping_mul(0x01000193) ^ u32::from(b.to_ascii_lowercase())
            });
            let variant = variants
                .iter()
                .find(|v| v.name == hash)
                .with_context(|| format!("missing {name}"))?;
            assert!(!variant.textures.is_empty());
            for binding in &variant.textures {
                read(binding.texture)?;
            }
        }
    }
    let modern = read(Tgi {
        type_id: types::MODL,
        group: 1,
        instance: 0xE4AB1,
    })?;
    let model = oh_formats::rcol::parse(&modern)?;
    let mut base_count = 0;
    for lod in model.lods()? {
        let external;
        let child;
        let source = if lod.is_external() {
            external = read(lod.target)?;
            child = oh_formats::rcol::parse(&external)?;
            &child
        } else {
            &model
        };
        let states = source.geometry_variants_for(lod.target)?;
        assert!(
            states.iter().all(|v| v.name != 2510516222),
            "unexpected Full state"
        );
        base_count += source
            .base_geometry_for(lod.target)?
            .iter()
            .map(|g| g.indices.len())
            .sum::<usize>();
    }
    assert!(base_count > 0);
    Ok(())
}

#[test]
#[ignore = "requires P01 .nhd"]
fn saved_book_component_inventory() -> Result<()> {
    let package = oh_dbpf::Package::open(std::env::var_os("OPENHOOD_TEST_NHD").context("save")?)?;
    let mut counts = std::collections::BTreeMap::new();
    let mut shelves = 0;
    let mut modern = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == 0x4d1a5589)
    {
        let Some(keys) = package.entries().iter().find(|e| {
            e.tgi.type_id == 0x05ed1226
                && e.tgi.group == 0x00f0b54d
                && e.tgi.instance == entry.tgi.instance
        }) else {
            continue;
        };
        let bytes = package.read(keys)?;
        let keys = oh_formats::lot::parse_key_table(&bytes)?;
        oh_formats::lot::parse_placements(&package.read(entry)?)?.read_records(&keys, |row| {
            if row.prefix.id == 0xAE6600504B9140E0 {
                shelves += 1;
                assert_eq!(
                    keys.keys[&row.model_keys.unwrap()[0]],
                    Tgi {
                        type_id: types::MODL,
                        group: 1,
                        instance: 0x31CA4D
                    }
                );
                assert_eq!(keys.keys[&row.prefix.catalog_ref].instance, 3291);
                assert_eq!(keys.keys[&row.prefix.visual_ref].instance, 0x31CA4D);
                assert_eq!(row.visual_state, Some((2510516222, u32::MAX)));
            }
            if row.prefix.id == 0x2A9E0050D2C45850 {
                modern += 1;
                assert_eq!(
                    keys.keys[&row.model_keys.unwrap()[0]],
                    Tgi {
                        type_id: types::MODL,
                        group: 1,
                        instance: 0xE4AB1
                    }
                );
                assert_eq!(row.visual_state, Some((2322353721, u32::MAX)));
            }
            if let Some(k) = keys.keys.get(&row.prefix.catalog_ref) {
                if k.type_id == types::OBJD && matches!(k.instance, 0x3a6 | 0x3d3 | 0x9af) {
                    *counts
                        .entry((
                            k.instance,
                            row.visual_state.is_some(),
                            row.model_material.is_some(),
                        ))
                        .or_insert(0usize) += 1;
                }
            }
        })?;
    }
    assert_eq!(
        counts.into_iter().collect::<Vec<_>>(),
        [
            ((934, true, true), 748),
            ((979, true, true), 437),
            ((2479, true, true), 120)
        ]
    );
    assert_eq!(shelves, 1, "saved library bookshelf");
    assert_eq!(modern, 1, "saved modern bookshelf");
    Ok(())
}
