use image::{Rgb, RgbImage};
use oh_tools::frame_compare::{
    compare, fit, heatmap, histograms, is_neighborhood_of, save_neighborhood, side_by_side, ssim,
    Building, ViewSet, BINS,
};

fn checker(size: u32, cell: u32) -> RgbImage {
    RgbImage::from_fn(size, size, |x, y| {
        if (x / cell + y / cell).is_multiple_of(2) {
            Rgb([20, 40, 60])
        } else {
            Rgb([220, 200, 180])
        }
    })
}

#[test]
fn identical_frames_score_perfectly() -> anyhow::Result<()> {
    let image = checker(32, 4);
    let metrics = compare(&image, &image)?;
    assert!((metrics.ssim - 1.).abs() < 1e-9);
    assert_eq!(metrics.mean_abs_diff, 0.);
    assert_eq!(metrics.histogram_intersection, [1.; 3]);
    assert_eq!(metrics.mean_rgb[0], metrics.mean_rgb[1]);
    Ok(())
}

#[test]
fn structure_and_color_changes_lower_the_right_metrics() -> anyhow::Result<()> {
    let base = checker(32, 4);
    // Same colors at a different pattern: histograms match, structure does not.
    let moved = checker(32, 8);
    let metrics = compare(&base, &moved)?;
    assert!(metrics.ssim < 0.6, "ssim {}", metrics.ssim);
    assert!(metrics.histogram_intersection.iter().all(|&h| h > 0.99));
    // Uniform brightening by 30 keeps structure but shifts color.
    let brighter = RgbImage::from_fn(32, 32, |x, y| {
        Rgb(base.get_pixel(x, y).0.map(|c| c.saturating_add(30)))
    });
    let metrics = compare(&base, &brighter)?;
    assert!(metrics.ssim > 0.9, "ssim {}", metrics.ssim);
    assert!((metrics.mean_abs_diff - 30.).abs() < 1e-9);
    assert!(metrics.histogram_intersection.iter().all(|&h| h < 0.6));
    assert!(compare(&base, &checker(16, 4)).is_err());
    Ok(())
}

#[test]
fn histograms_are_normalized_per_channel() {
    let bins = histograms(&RgbImage::from_pixel(4, 4, Rgb([0, 128, 255])));
    assert_eq!(bins[0][0], 1.);
    assert_eq!(bins[1][BINS / 2], 1.);
    assert_eq!(bins[2][BINS - 1], 1.);
    assert_eq!(ssim(&RgbImage::new(4, 4), &RgbImage::new(4, 4)), 1.);
}

#[test]
fn heatmap_ramps_from_black_through_red_to_white() {
    let black = RgbImage::new(3, 1);
    let other = RgbImage::from_vec(3, 1, vec![0, 0, 0, 85, 85, 85, 255, 255, 255]).unwrap();
    let map = heatmap(&black, &other);
    assert_eq!(map.get_pixel(0, 0).0, [0, 0, 0]);
    assert_eq!(map.get_pixel(1, 0).0, [255, 0, 0]);
    assert_eq!(map.get_pixel(2, 0).0, [255, 255, 255]);
    let pair = side_by_side(&black, &other);
    assert_eq!(pair.dimensions(), (6, 1));
    assert_eq!(pair.get_pixel(5, 0).0, [255, 255, 255]);
    assert_eq!(fit(checker(8, 2), [4, 4]).dimensions(), (4, 4));
}

#[test]
fn reads_the_repository_view_set() -> anyhow::Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/original-client/monotone-noon.views.json");
    let set = ViewSet::read(&path)?;
    assert_eq!(set.resolution, [1024, 768]);
    assert_eq!(set.views.len(), 6);
    assert!(set
        .views
        .iter()
        .any(|view| view.building == Building::WallsDown));
    assert!(set.views.iter().all(|view| view.original.is_some()));
    assert!(set.save.is_none());
    let dir = tempfile::tempdir()?;
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, r#"{"lot":"a#b","resolution":[0,1],"views":[]}"#)?;
    assert!(ViewSet::read(&bad).is_err());
    Ok(())
}

#[test]
fn views_file_save_resolves_against_its_folder() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let views = dir.path().join("views.json");
    let pose = r#""views":[{"name":"a","eye":[0,1,0],"target":[1,0,1],"building":"walls-down"}]"#;
    std::fs::write(
        &views,
        format!(r#"{{"lot":"W.world#k","save":"Fixture.sims3","resolution":[4,3],{pose}}}"#),
    )?;
    let set = ViewSet::read(&views)?;
    assert_eq!(set.save, Some(dir.path().join("Fixture.sims3")));
    assert_eq!(set.views[0].building, Building::WallsDown);
    let absolute = dir.path().join("elsewhere").join("Other.sims3");
    let json = serde_json::json!({
        "lot": "W.world#k",
        "save": absolute,
        "resolution": [4, 3],
        "views": [{"name": "a", "eye": [0, 1, 0], "target": [1, 0, 1], "building": "roof"}],
    });
    std::fs::write(&views, serde_json::to_vec(&json)?)?;
    assert_eq!(ViewSet::read(&views)?.save, Some(absolute));
    std::fs::write(
        &views,
        format!(r#"{{"lot":"W.world#k","resolution":[4,3],{pose}}}"#),
    )?;
    assert_eq!(ViewSet::read(&views)?.save, None);
    Ok(())
}

#[test]
fn save_folder_selects_the_neighborhood_of_the_lot_world() -> anyhow::Result<()> {
    assert!(is_neighborhood_of(
        "Sunset Valley_0x0859db3c.nhd",
        "Sunset Valley"
    ));
    assert!(is_neighborhood_of(
        "sunset valley_0x0859DB3C.NHD",
        "Sunset Valley"
    ));
    assert!(!is_neighborhood_of(
        "Sunset Valley_0x0859db3cExportDB.package",
        "Sunset Valley"
    ));
    assert!(!is_neighborhood_of(
        "Sunset Valley_0x0859db3.nhd",
        "Sunset Valley"
    ));
    assert!(!is_neighborhood_of(
        "Riverview_0x0859db3c.nhd",
        "Sunset Valley"
    ));
    assert!(!is_neighborhood_of(".nhd", "Sunset Valley"));

    let dir = tempfile::tempdir()?;
    let save = dir.path().join("Fixture.sims3");
    std::fs::create_dir(&save)?;
    assert!(save_neighborhood(&save, "Sunset Valley.world").is_err());
    let nhd = save.join("Sunset Valley_0x0859db3c.nhd");
    for name in [
        "Sunset Valley_0x0859db3c.nhd",
        "Sunset Valley_0x0859db3cExportDB.package",
        "Riverview_0x00000001.nhd",
        "TravelDB.package",
    ] {
        std::fs::write(save.join(name), b"")?;
    }
    assert_eq!(save_neighborhood(&save, "Sunset Valley.world")?, nhd);
    assert_eq!(save_neighborhood(&nhd, "Sunset Valley.world")?, nhd);
    std::fs::write(save.join("Sunset Valley_0x00000002.nhd"), b"")?;
    assert!(save_neighborhood(&save, "Sunset Valley.world").is_err());
    assert!(save_neighborhood(&save.join("TravelDB.package"), "Sunset Valley.world").is_err());
    Ok(())
}
