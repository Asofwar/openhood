//! What a catalog of the player's packages would change. The catalog reads
//! the game alone; this measures the difference and asserts none of it.

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, save_objects, types};
use oh_vfs::{GameInstall, Vfs};

use super::{find_product, index_object_links, lists, Product};

fn product(vfs: &Vfs, key: Tgi) -> Result<Option<Product>> {
    find_product(key, |key| {
        let Some(row) = vfs.get(&key) else {
            return Ok(None);
        };
        Ok(Some(Product::new(
            key,
            objd::catalog_entry(&vfs.read(&row)?)?,
        )))
    })
}

/// The fields a script can ask for, without the materials.
fn fields(product: &Product) -> Vec<(&'static str, String)> {
    let o = &product.object;
    macro_rules! fields {
        ($($name:ident),*) => { vec![$((stringify!($name), format!("{:?}", o.$name))),*] };
    }
    fields![
        name_key,
        description_key,
        internal_name,
        instance_name,
        price,
        fire_type,
        environment_score,
        catalog_status,
        stealable,
        repossessable,
        sort_priority,
        product_set,
        levels,
        show_in_catalog,
        object_flags,
        secondary_flags,
        movement_flags,
        function_categories,
        room_categories,
        first_subcategories,
        second_subcategories,
        build_categories,
        placement_masks,
        wall_placement,
        model_link,
        diagonal_product,
        preset_ids
    ]
}

fn differences(before: Option<&Product>, after: Option<&Product>) -> Vec<&'static str> {
    match (before, after) {
        (None, None) => Vec::new(),
        (Some(before), Some(after)) => fields(before)
            .into_iter()
            .zip(fields(after))
            .filter(|(old, new)| old != new)
            .map(|(old, _)| old.0)
            .collect(),
        (None, Some(_)) => vec!["found"],
        (Some(_), None) => vec!["lost"],
    }
}

/// Prints only keys, class names and counts.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn the_catalog_with_the_content_of_the_player() -> Result<()> {
    let path = |name| std::env::var_os(name).map(PathBuf::from).context(name);
    let game = GameInstall::discover(&path("OPENHOOD_GAME_DIR")?)?;
    let installed = Vfs::new(game.sources().to_vec())?;
    let all = game.with_user_content(&path("OPENHOOD_USER_DIR")?)?;
    let player = Vfs::new(all.sources().to_vec())?;
    let origin = |key: Tgi| {
        let row = player.find(&key)?;
        let label = player.source(&row)?.1;
        Some(match label {
            "Mods" | "DCCache" => label.to_owned(),
            "Base game" => "game".to_owned(),
            _ if label.starts_with("EP") || label.starts_with("SP") => "game".to_owned(),
            _ => format!("user:{label}"),
        })
    };
    let own = |key: Tgi| origin(key).filter(|label| label != "game");

    for (name, type_id) in [("OBJD", types::OBJD), ("OBJK", types::OBJK)] {
        let mut counts = BTreeMap::<String, [usize; 3]>::new();
        for row in player.iter_type(type_id) {
            let key = row.tgi();
            let Some(label) = own(key) else { continue };
            let count = counts.entry(label).or_default();
            let Some(old) = installed.get(&key) else {
                count[0] += 1;
                continue;
            };
            count[1] += 1;
            if installed.read(&old)? == player.read(&row)? {
                continue;
            }
            count[2] += 1;
            if type_id == types::OBJD {
                let [before, after] =
                    [&installed, &player].map(|vfs| product(vfs, key).ok().flatten());
                println!(
                    "REPLACED {key} {:?}: {:?}",
                    after.as_ref().map(|p| &p.object.internal_name),
                    differences(before.as_ref(), after.as_ref())
                );
            }
        }
        for (label, [added, replaced, changed]) in counts {
            println!("{name} {label}: added {added}, replaced {replaced}, other bytes {changed}");
        }
    }

    let [before, after] = [&installed, &player].map(|vfs| lists::object_products(vfs, vfs));
    println!("LIST objects: {} -> {}", before.len(), after.len());
    let all = lists::Filters {
        buy: u32::MAX,
        build: u32::MAX,
        functions: [u64::MAX; 2],
        room_types: u64::MAX,
        excluded_types: 0,
        rooms: u32::MAX,
        excluded_rooms: 0,
    };
    let build = 3_489_660_927;
    for (name, filters) in [
        (
            "stolen at school",
            lists::Filters {
                build,
                functions: [1 << 50, u64::MAX],
                ..all
            },
        ),
        (
            "stolen at work",
            lists::Filters {
                build,
                buy: 4,
                ..all
            },
        ),
        (
            "stolen anywhere",
            lists::Filters {
                build,
                buy: 128,
                ..all
            },
        ),
    ] {
        let count = |rows: &[Product]| {
            let rows = rows.iter().filter(|row| filters.includes(&row.object));
            let (listed, fit): (Vec<_>, Vec<_>) = (
                rows.clone().collect(),
                rows.filter(|row| row.object.show_in_catalog && row.object.stealable)
                    .collect(),
            );
            (listed.len(), fit.len())
        };
        println!("LIST {name}: {:?} -> {:?}", count(&before), count(&after));
    }

    let slot = crate::save_slot::IndexedSaveSlot::open(&path("OPENHOOD_BOOT_SAVE")?)?;
    let bytes = slot.active_world_objects()?;
    let graph = save_objects::parse(&bytes)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let links = index_object_links(&player);
    let mut kinds = BTreeMap::<String, usize>::new();
    let mut foreign = BTreeMap::<(Tgi, String, String), [usize; 2]>::new();
    let mut groups = HashSet::new();
    let mut changed = BTreeMap::<(Tgi, String), usize>::new();
    for object in &saved.objects {
        let Some(key) = object.catalog else {
            *kinds.entry("no key".to_owned()).or_default() += 1;
            continue;
        };
        let linked = find_product(key, |key| Ok(links.get(&key).cloned()))?;
        let found = match key.type_id {
            types::OBJD => product(&player, key)?,
            _ => linked.clone(),
        };
        let kind = match key.type_id {
            types::OBJD => "OBJD",
            types::OBJK => "OBJK",
            _ => "other",
        };
        let answer = if found.is_some() { "product" } else { "none" };
        *kinds.entry(format!("{kind} {answer}")).or_default() += 1;
        let from = own(key).or_else(|| own(found.as_ref()?.key));
        if let Some(from) = from {
            let class = object.script_class.as_deref().unwrap_or("-").to_owned();
            let count = foreign.entry((key, from, class)).or_default();
            count[0] += 1;
            count[1] += usize::from(object.transform.is_some());
            groups.insert(object.group_id);
        }
        // Today a key of an OBJK already reaches the player's packages.
        if key.type_id == types::OBJD {
            let before = product(&installed, key)?;
            let difference = differences(before.as_ref(), found.as_ref());
            if !difference.is_empty() {
                *changed.entry((key, format!("{difference:?}"))).or_default() += 1;
            }
        }
    }
    println!("SAVED {} objects: {kinds:?}", saved.objects.len());
    for ((key, from, class), [count, placed]) in &foreign {
        println!("FOREIGN {key} {from} {class}: {count}, placed {placed}");
    }
    println!(
        "FOREIGN objects {}, kinds {}, groups {}",
        foreign.values().map(|count| count[0]).sum::<usize>(),
        foreign.len(),
        groups.len()
    );
    for ((key, difference), count) in &changed {
        println!("ANSWER {key}: {count} objects, {difference}");
    }
    println!("ANSWER objects {}", changed.values().sum::<usize>());
    Ok(())
}

/// Every catalog record of the player's packages answers a query by its own
/// key: a record that cannot be read would end a session. Prints only counts.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE, OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
fn an_object_of_the_store_in_the_world_has_its_product() -> Result<()> {
    use super::{moodlets, presets, product_text, resolve, resources};

    resources::configure_for_tests()?;
    let player = resources::player_vfs()?;
    let game = resources::catalog_index().context("no catalog")?;
    let (mut added, mut replaced, mut removed, mut without_model) = (0, 0, 0, 0);
    for row in player.iter_type(types::OBJD) {
        let key = row.tgi();
        if player.is_removed(&row)? {
            anyhow::ensure!(resolve(key)?.is_none(), "{key} is removed");
            removed += 1;
            continue;
        }
        let bytes = player.read(&row)?;
        let found = resources::find_installed_resource(key)?;
        anyhow::ensure!(found.as_deref() == Some(&*bytes), "{key} is not read");
        // A damaged record is no product, which the next line would report.
        let found = resolve(key).with_context(|| key.to_string())?;
        let Some(found) = found else {
            let model = oh_formats::objd::catalog_entry(&bytes)?.model_link;
            let missing = model.map_or(true, |model| player.get(&model).is_none());
            anyhow::ensure!(key.group & 0x0100_0000 != 0 && missing, "{key} no product");
            without_model += 1;
            continue;
        };
        for operation in [1, 2, super::INSTANCE_NAME] {
            let text = product_text(&found.object, operation);
            anyhow::ensure!(text.is_some_and(|text| !text.is_null()), "{key} text");
        }
        presets::List::new(key, &found.object).query(17, 0);
        anyhow::ensure!(moodlets::bytes(key).as_deref() == Some(&*bytes), "{key}");
        match game.get(&key) {
            None => added += 1,
            Some(old) if game.read(&old)? != bytes => replaced += 1,
            Some(_) => {}
        }
    }
    println!(
        "PRODUCTS added {added}, replaced {replaced}, removed {removed}, no model {without_model}"
    );
    anyhow::ensure!(added > 0, "the profile has no store and no mods");

    let (mut listed, mut changed, mut other_price) = (0, 0, 0);
    for row in lists::objects().context("no list")? {
        let found = resolve(row.key)?.with_context(|| format!("{} of the list", row.key))?;
        let difference = differences(Some(row), Some(&found));
        anyhow::ensure!(difference.is_empty(), "{}: {difference:?}", row.key);
        let before = product(game, row.key).ok().flatten();
        let difference = differences(before.as_ref(), Some(row));
        listed += 1;
        changed += usize::from(!difference.is_empty());
        if difference.contains(&"price") {
            other_price += 1;
            println!("PRICE {} differs from the game", row.key);
        }
    }
    println!("LISTED {listed}, changed by mods {changed}, with another price {other_price}");

    let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("OPENHOOD_BOOT_SAVE")?;
    let slot = crate::save_slot::IndexedSaveSlot::open(&PathBuf::from(save))?;
    let bytes = slot.active_world_objects()?;
    let graph = save_objects::parse(&bytes)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let (mut own, mut priced) = (0, 0);
    for key in saved.objects.iter().filter_map(|object| object.catalog) {
        if key.type_id != types::OBJD || find_product(key, |key| Ok(game.get(&key)))?.is_some() {
            continue;
        }
        let found = resolve(key)?.with_context(|| format!("{key} of the save"))?;
        own += 1;
        priced += usize::from(found.object.price > 0.);
    }
    println!("SAVED outside the game {own}, with a price {priced}");
    Ok(())
}
