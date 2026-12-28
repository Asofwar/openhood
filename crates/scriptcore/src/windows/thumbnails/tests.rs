use super::*;

#[test]
fn model_thumbnail_preserves_the_low_word_and_hashes_material_bytes_after_geometry() {
    let mut req = request();
    req.source = key(types::MODL, 1);
    req.material = 0x12_00_00_00;
    req.geometry = 0;
    let result = req.key(2, None).unwrap();
    assert_eq!(result.type_id, 0xad36_6f96);
    assert_eq!(result.instance, 0x0000_0012_90ab_cdef);
    assert_eq!(result.group, 1);
    req.geometry = 1;
    assert_ne!(req.key(2, None), Some(result));
    req.source.group = 0x02c3_bdf7;
    assert_eq!(req.key(0, None), Some(key(0x7aed_2fc0, 0x02c3_bdf7)));
}

fn key(type_id: u32, group: u32) -> Tgi {
    Tgi {
        type_id,
        group,
        instance: 0x1234_5678_90ab_cdef,
    }
}

fn request() -> Request {
    Request {
        source: key(types::SIMO, 0xa012_3456),
        template: 0,
        index: 0,
        age_gender: 0x1120,
        size: 2,
        live_update: false,
        camera: 0,
        technique: 0,
        geometry: 3,
        material: 7,
        placeholder: 0,
        do_not_cache: false,
        additional_sizes: 0,
    }
}

#[test]
fn ui_image_keys_use_dds_groups_and_the_full_source_identity() {
    let mut req = request();
    for (group, first) in [
        (0x0272_2299, 0x4638_d6d0),
        (0x024b_9fca, 0x85aa_4520),
        (0x0276_a838, 0x56fe_4680),
        (0x02bd_69a0, 0x56fe_4680),
        (0x0e99_28a8, 0x0e99_21f0),
        (0x0233_c64c, 0x7461_adb0),
    ] {
        req.source = key(types::DDS, group);
        for size in 0..4 {
            assert_eq!(
                ui::image_key(&req, size, None, |_| unreachable!()),
                Some(key(first + size, group))
            );
        }
    }
    for kind in [types::DDS, 0x0276_a838, 0x1234_5678] {
        req.source = key(kind, 3);
        assert_eq!(
            ui::image_key(&req, 3, None, |_| unreachable!()),
            Some(key(types::IMAG_PNG, 3))
        );
    }
}

#[test]
fn ui_catalog_replacements_take_precedence_over_size_specific_readers() {
    let mut req = request();
    for (source, first) in [
        (objd::build::FENCE, 0x2653_e3c8),
        (types::STAIR_STYLE, 0x5de9_dba0),
        (types::RAILING_STYLE, 0x2d42_84f0),
        (oh_formats::catalog_wall::FINISH_TYPE, 0x0589_dc44),
        (objd::build::FIREPLACE, 0x05b1_7698),
    ] {
        req.source = key(source, 0xab00_0555);
        assert_eq!(ui::catalog(req.source), Some(key(source, 0xab00_0000)));
        assert_eq!(
            ui::image_key(&req, 2, None, |_| unreachable!()),
            Some(key(first + 2, req.source.group))
        );
        assert_eq!(
            ui::image_key(&req, 2, Some(77), |_| unreachable!()),
            Some(Tgi {
                instance: 77,
                ..key(CUSTOM + 2, 0xab00_0000)
            })
        );
    }
    req.source = key(types::ROOF_PATTERN, 0xfe00_0200);
    assert_eq!(ui::catalog(req.source), Some(req.source));
    req.source = key(types::MODL, 0x02c3_bdf7);
    let expected = key(CUSTOM + 1, 0);
    assert_eq!(
        ui::image_key(&req, 1, None, |key| Some(key == expected)),
        Some(expected)
    );
    assert_eq!(ui::image_key(&req, 1, None, |_| None), None);
}

#[test]
fn ui_invalid_sizes_do_not_index_the_table_or_queue_jobs() {
    for size in [-1, 4, i32::MIN, i32::MAX] {
        assert_eq!(
            thumbnail_image([0; 16], 0, 0, 0, size, false, 0, 0, 0, 0, 0, false, 0),
            Some(0)
        );
    }
}

#[test]
fn stale_or_mask_placeholders_never_prevent_a_thumbnail_request() {
    let mut registry = WindowRegistry::new();
    let mask = registry
        .register_image(ImageObject::HitMask(key(types::IMAG_PNG, 0)))
        .unwrap();
    for placeholder in [u32::MAX, mask] {
        let mut req = request();
        req.placeholder = placeholder;
        let image = Thumbnail::new(7, req, &Sizes::default(), None).unwrap();
        let handle = registry.register_thumbnail(image).unwrap();
        assert_eq!(thumbnail(&registry, handle).request.placeholder, 0);
        registry.release_image(handle);
        assert!(registry.images.contains_key(&mask));
    }
    registry.release_image(mask);
    assert!(registry.images.is_empty());
}

#[test]
fn the_sim_portrait_key_combines_pose_camera_technique_and_expansion() {
    let mut req = request();
    assert_eq!(req.key(2, None), Some(key(0x0580_a2ce, 0xa012_3456)));
    req.index = 0x100;
    assert_eq!(req.key(0, None), Some(key(0x0580_a2cc, 0xa000_0100)));
    req.index = 0x300;
    assert_eq!(req.key(3, None), Some(key(0x0580_a2cf, 0xa000_0100)));
    req.template = u64::MAX - 8;
    assert_eq!(req.key(1, None), Some(key(0x0580_a2cd, 0xa012_3456)));
    req.index = -1;
    req.camera = 1;
    req.technique = 4;
    assert_eq!(req.key(2, None), Some(key(0x0580_a2ce, 0xa014_0000)));
    req.index = 255;
    assert_eq!(req.key(2, None), Some(key(0x0580_a2ce, 0xa014_00ff)));
}

#[test]
fn missing_templates_fail_and_objects_replace_the_description() {
    let mut req = request();
    req.template = 9;
    assert!(!req.resolve(ThumbnailTemplate::Missing));
    let outfit = key(types::SIMO, 17);
    assert!(req.resolve(ThumbnailTemplate::Sim(Some(outfit))));
    assert_eq!(req.source, outfit);
    assert_eq!(req.template, 9);
    let product = key(types::OBJD, 0x9912_3000);
    assert!(req.resolve(ThumbnailTemplate::Object(Some(product))));
    assert_eq!(req.source, product);
    assert_eq!(req.template, 0);
    assert_eq!(req.key(2, None), Some(key(0x0580_a2b6, product.group)));
    assert_eq!(
        req.key(0, Some(39)),
        Some(Tgi {
            instance: 39,
            ..key(0x2e75_c764, 0x9900_0000)
        })
    );
}

#[test]
fn build_styles_preserve_the_selected_design_group_and_use_their_own_size_class() {
    let mut sizes = Sizes::default();
    sizes.0.insert(OBJECT, [Some([32, 27]); 4]);
    sizes.0.insert(0x6143_7143, [Some([19, 34]); 4]);
    let mut req = request();
    for (kind, base, expected) in [
        (objd::build::FENCE, 0x2653_e3c8, [32, 27]),
        (types::STAIR_STYLE, 0x5de9_dba0, [32, 27]),
        (types::RAILING_STYLE, 0x2d42_84f0, [32, 27]),
        (oh_formats::catalog_wall::FINISH_TYPE, 0x0589_dc44, [19, 34]),
    ] {
        req.source = key(kind, 0x8080_0041);
        for size in 0..4 {
            let image = req.key(size, None).unwrap();
            assert_eq!(image, key(base + size, req.source.group));
            assert_eq!(sizes.extent(image, size as usize), expected);
        }
    }
    req.source = key(oh_formats::catalog_foundation::TYPE, 0x2012_3456);
    for size in 0..4 {
        assert_eq!(
            req.key(size, None),
            Some(key(types::IMAG_PNG, req.source.group))
        );
    }
}

#[test]
fn dimensions_keep_the_rectangle_inside_a_power_of_two_texture() {
    let sizes = Sizes::parse(
        b"[ThumbnailDefault]\nsmall=(10, 20)\n[ThumbnailSIM]\nLarge = (77, 819) ; note\n",
    )
    .unwrap();
    let image = Thumbnail::new(8, request(), &sizes, None).unwrap();
    let slot = &image.variants[0];
    assert_eq!(slot.extent, [77, 512]);
    assert_eq!(slot.texture, [128, 512]);
    assert_eq!(slot.state, State::Pending);
}

#[test]
fn additional_sizes_are_ordered_and_have_their_own_cache_policy() {
    let mut req = request();
    req.do_not_cache = true;
    req.additional_sizes = 0xf000_000d;
    let image = Thumbnail::new(8, req, &Sizes::default(), None).unwrap();
    let keys: Vec<_> = image
        .variants
        .iter()
        .map(|v| (v.key.type_id, v.cache))
        .collect();
    assert_eq!(
        keys,
        [
            (0x0580_a2ce, false),
            (0x0580_a2cc, true),
            (0x0580_a2ce, true),
            (0x0580_a2cf, true)
        ]
    );
    assert_eq!(image.request.geometry, 3);
    assert_eq!(image.request.material, 7);
}

fn thumbnail(registry: &WindowRegistry, handle: u32) -> &Thumbnail {
    let ImageObject::Thumbnail(image) = &registry.images[&handle].source else {
        panic!("expected a thumbnail");
    };
    image
}

#[test]
fn the_next_pass_publishes_real_bytes_or_a_render_request_per_size() {
    let mut registry = WindowRegistry::new();
    let mut jobs = Queue::new();
    let mut req = request();
    req.additional_sizes = 3;
    let image = Thumbnail::new(7, req, &Sizes::default(), None).unwrap();
    let handle = registry.register_thumbnail(image).unwrap();
    jobs.submit(handle, thumbnail(&registry, handle), |world, key| {
        assert_eq!(world, 7);
        match key.type_id & 3 {
            0 => Ok(None),
            1 => anyhow::bail!("synthetic read failure"),
            _ => Ok(Some(Arc::from([2, 4, 6]))),
        }
    });
    assert!(jobs.jobs.drain_due(0).is_empty());
    assert!(thumbnail(&registry, handle)
        .variants
        .iter()
        .all(|v| v.state == State::Pending));
    registry.publish_thumbnails(jobs.drain());
    let variants = &thumbnail(&registry, handle).variants;
    assert_eq!(variants[0].state, State::Packed(Arc::from([2, 4, 6])));
    assert_eq!(variants[1].state, State::NeedsRender);
    assert_eq!(variants[2].state, State::Failed);
    assert!(jobs.drain().is_empty());
}

#[test]
fn only_the_same_world_and_cacheable_size_share_a_read() {
    let mut registry = WindowRegistry::new();
    let mut jobs = Queue::new();
    for (owner, disabled) in [(7, false), (7, false), (8, false), (7, true)] {
        let mut req = request();
        req.do_not_cache = disabled;
        let image = Thumbnail::new(owner, req, &Sizes::default(), None).unwrap();
        let handle = registry.register_thumbnail(image).unwrap();
        jobs.submit(handle, thumbnail(&registry, handle), |_, _| Ok(None));
        registry.release_image(handle);
    }
    assert_eq!(jobs.jobs.len(), 3);
    registry.publish_thumbnails(jobs.drain());
    assert!(registry.images.is_empty());
}

#[test]
fn household_eviction_separates_reads_and_expires_with_the_world() -> Result<()> {
    use oh_dbpf::{Package, PackageWriter};
    let _serial = crate::saved_native_reader::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut writer = PackageWriter::new();
    let image = key(FIRST_IMAGE + 2, 0);
    let others = [
        key(FIRST_IMAGE + 1, 0),
        key(FIRST_IMAGE + 2, 1),
        key(0x0580_a2ce, 0),
    ];
    for k in [image].into_iter().chain(others) {
        writer.add(k, b"packed", true)?;
    }
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let mount = save_resource_scope::mount_saved_world(Arc::clone(&package), None, None)?;
    let mut req = request();
    req.source = key(0x0b3a_415e, 0);
    let thumb = Thumbnail::new(0, req, &Sizes::default(), None).unwrap();
    let mut jobs = Queue::new();
    jobs.submit(1, &thumb, load);
    jobs.invalidate(0, Arc::clone(&package), vec![image]);
    jobs.submit(2, &thumb, load);
    assert!(save_resource_scope::contains(&image));
    assert_eq!(
        jobs.drain(),
        [
            (vec![(1, 0)], State::Packed(Arc::from(b"packed".as_slice()))),
            (vec![(2, 0)], State::NeedsRender),
        ]
    );
    assert!(!save_resource_scope::contains(&image));
    assert!(save_resource_scope::household_image_evicted(image));
    assert!(others.iter().all(save_resource_scope::contains));
    drop(mount);
    let _remount = save_resource_scope::mount_saved_world(Arc::clone(&package), None, None)?;
    assert!(save_resource_scope::contains(&image));
    assert!(!save_resource_scope::household_image_evicted(image));
    jobs.invalidate(0, package, vec![image]);
    jobs.cancel_invalidations();
    assert!(jobs.drain().is_empty());
    assert!(save_resource_scope::contains(&image));
    Ok(())
}

#[test]
fn the_placeholder_survives_its_script_handle_and_its_references_are_released() {
    let mut registry = WindowRegistry::new();
    let placeholder = registry
        .register_image(ImageObject::Bitmap(key(types::IMAG_PNG, 0)))
        .unwrap();
    let mut req = request();
    req.placeholder = placeholder;
    let image = Thumbnail::new(0, req, &Sizes::default(), None).unwrap();
    let handle = registry.register_thumbnail(image).unwrap();
    registry.release_image(placeholder);
    assert!(registry.images.contains_key(&placeholder));
    registry.release_image(handle);
    assert!(registry.images.is_empty());
}

/// Two quick changes of a look leave a picture behind that was never drawn.
#[test]
fn an_unfinished_placeholder_shows_its_own() {
    let mut registry = WindowRegistry::new();
    let mut add = |instance, placeholder, state| {
        let mut req = request();
        req.source.instance = instance;
        req.placeholder = placeholder;
        let mut image = Thumbnail::new(0, req, &Sizes::default(), None).unwrap();
        image.variants[0].state = state;
        registry.register_thumbnail(image).unwrap()
    };
    let drawn = add(1, 0, State::Packed(Arc::from(&[1u8][..])));
    let skipped = add(2, drawn, State::NeedsRender);
    let failed = add(3, skipped, State::Failed);
    let first = add(4, 0, State::Pending);
    let instance = |handle| registry.shown_key(handle).unwrap().instance;
    for handle in [drawn, skipped, failed] {
        assert_eq!(instance(handle), 1);
    }
    assert_eq!(instance(first), 4);
    assert!(registry.shown_key(0).is_none());
}

/// The script asks for one picture after another, each with the one it shows
/// as the placeholder, and drops the old image.
#[test]
fn a_long_edit_keeps_only_the_pictures_it_still_shows() {
    let mut registry = WindowRegistry::new();
    let mut shown = 0;
    let request_next = |registry: &mut WindowRegistry, shown: &mut u32| {
        let mut req = request();
        req.placeholder = *shown;
        let image = Thumbnail::new(0, req, &Sizes::default(), None).unwrap();
        let next = registry.register_thumbnail(image).unwrap();
        registry.release_image(*shown);
        *shown = next;
    };
    let picture = State::Packed(Arc::from(&[1u8][..]));
    for _ in 0..5 {
        request_next(&mut registry, &mut shown);
        assert!(registry.images.len() <= 2);
        registry.publish_thumbnails(vec![(vec![(shown, 0)], picture.clone())]);
        assert_eq!(registry.images.len(), 1);
    }
    for _ in 0..5 {
        request_next(&mut registry, &mut shown);
        registry.publish_thumbnails(vec![(vec![(shown, 0)], State::Failed)]);
        // The last good picture stays behind the one that failed.
        assert_eq!(registry.images.len(), 2);
    }
    registry.release_image(shown);
    assert!(registry.images.is_empty());
}

#[test]
fn malformed_and_truncated_ini_data_stays_bounded() {
    for bytes in [
        &b"\xff"[..],
        b"[x]\nlarge=(0,1)",
        b"[x]\nlarge=(99,)",
        b"[x]\nlarge=(-3,1)",
    ] {
        assert!(Sizes::parse(bytes).is_none());
    }
    let bytes = b"[x]\nlarge=(11,71)\n";
    for len in 0..=bytes.len() {
        let _ = Sizes::parse(&bytes[..len]);
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and the base game packages"]
fn installed_size_sections_cover_sim_and_product_requests() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    for name in ["FullBuild0", "DeltaBuild0"] {
        let package =
            oh_dbpf::Package::open(root.join(format!("GameData/Shared/Packages/{name}.package")))?;
        let entry = package.entries().iter().find(|e| e.tgi == SIZES).unwrap();
        let sizes = Sizes::parse(&package.read(entry)?).unwrap();
        for section in [SIM, OBJECT, DEFAULT] {
            assert!(sizes.0[&section].iter().all(Option::is_some));
        }
    }
    Ok(())
}
