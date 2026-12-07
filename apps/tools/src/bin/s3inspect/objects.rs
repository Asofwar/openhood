use std::io::Write;

use anyhow::{ensure, Result};
use oh_assets::catalog::Catalog;
use oh_formats::types;
use oh_vfs::Vfs;

pub(super) fn run(
    vfs: &Vfs,
    locale: u8,
    query: Option<&str>,
    output: &mut impl Write,
) -> Result<()> {
    let catalog = Catalog::new(vfs, locale)?;
    let query = query.map(str::to_lowercase);
    let mut failures = 0;
    writeln!(output, "OBJD\tModel\tPrice\tCategory\tName")?;
    for entry in vfs.iter_type(types::OBJD) {
        let object = match catalog.resolve(entry.tgi()) {
            Ok(object) => object,
            Err(error) => {
                eprintln!("{error:#}");
                failures += 1;
                continue;
            }
        };
        if query
            .as_ref()
            .is_some_and(|query| !object.name.to_lowercase().contains(query))
        {
            continue;
        }
        let model = object
            .mesh_tgi
            .map_or_else(|| "-".into(), |key| key.to_string());
        writeln!(
            output,
            "{}\t{model}\t{}\t{}\t{:?}",
            entry.tgi(),
            object.properties.price,
            categories(&object.properties),
            object.name
        )?;
    }
    ensure!(failures == 0, "cannot read {failures} catalog entries");
    Ok(())
}

fn categories(object: &oh_formats::objd::Object) -> String {
    let category = object.function_categories;
    if category == 0 {
        return match (object.build_categories, object.room_categories) {
            (0, 0) => "-".into(),
            (0, rooms) => format!("Room ({rooms:08X})"),
            (build, _) => format!("Build ({build:08X})"),
        };
    }
    const LABELS: &[(u32, &str)] = &[
        (0x0000_0002, "Appliances"),
        (0x0000_0004, "Electronics"),
        (0x0000_0008, "Entertainment"),
        (0x0000_0020, "Lighting"),
        (0x0000_0040, "Plumbing"),
        (0x0000_0080, "Decor"),
        (0x0000_0100, "Kids"),
        (0x0000_0200, "Storage"),
        (0x0000_0800, "Comfort"),
        (0x0000_1000, "Surfaces"),
        (0x0000_2000, "Vehicles"),
        (0x0000_4000, "Pets"),
        (0x0000_8000, "ShowStage"),
        (0x0001_0000, "Resort"),
        (0x4000_0000, "Debug"),
        (0x8000_0000, "Default"),
    ];
    let mut names = Vec::new();
    let mut unknown = category;
    for &(flag, name) in LABELS {
        if category & flag != 0 {
            names.push(name.to_owned());
            unknown &= !flag;
        }
    }
    if unknown != 0 {
        names.push(format!("{unknown:08X}"));
    }
    names.join(", ")
}
