//! Signature checks for the normal version-20 OBJN catalog refresh path.
//!
//! The Steam 1.67 loader compares group signatures with mounted SignatureMap
//! resources before trying the primary and fallback catalog keys.

use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{objd, types};
use oh_vfs::Vfs;

use super::SavedWorldObject;

const SIGNATURE_MAP: u32 = 0x94c5_d14a;
const WORLD_LOAD_HEADER: Tgi = Tgi {
    type_id: 0x9062_4c1b,
    group: 0,
    instance: 1,
};

type Signatures = HashMap<u64, u32>;

#[derive(Debug)]
pub(crate) struct GroupSignatures {
    object_keys: Signatures,
    visuals: Signatures,
    /// Every OBJK and VPXY row in file order, as the lot loader walks them.
    rows: Vec<(u32, u64, u32)>,
}

impl GroupSignatures {
    pub(super) fn read(mut bytes: &[u8]) -> Result<Self> {
        let version = take::<4>(&mut bytes)?;
        ensure!(
            u32::from_le_bytes(version) == 20,
            "unsupported OBJN signature header"
        );
        let (kind, object_rows) = read_rows(&mut bytes)?;
        ensure!(kind == types::OBJK, "missing OBJN object signature table");
        let (kind, visual_rows) = read_rows(&mut bytes)?;
        ensure!(kind == types::VPXY, "missing OBJN visual signature table");
        let rows = object_rows
            .iter()
            .map(|&(key, signature)| (types::OBJK, key, signature))
            .chain(
                visual_rows
                    .iter()
                    .map(|&(key, signature)| (types::VPXY, key, signature)),
            )
            .collect();
        Ok(Self {
            object_keys: first_signatures(object_rows),
            visuals: first_signatures(visual_rows),
            rows,
        })
    }

    pub(super) fn signatures(&self, catalog: Option<Tgi>, visual: Option<Tgi>) -> SavedSignatures {
        let Some((object, visual)) = dependency_instances(catalog, visual) else {
            return SavedSignatures::default();
        };
        SavedSignatures {
            object: self.object_keys.get(&object).copied(),
            visual: self.visuals.get(&visual).copied(),
        }
    }
}

/// Authored signature stamps for the dependency lookups used by this OBJN row.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SavedSignatures {
    object: Option<u32>,
    visual: Option<u32>,
}

#[derive(Debug)]
pub(crate) struct SubstitutionRequest {
    guid: u64,
    group_id: u64,
    catalog: Option<Tgi>,
    alternate: Tgi,
    visual: Option<Tgi>,
    signatures: SavedSignatures,
}

impl SubstitutionRequest {
    pub(super) fn from_object(object: &SavedWorldObject) -> Option<Self> {
        Some(Self {
            guid: object.guid,
            group_id: object.group_id,
            catalog: object.catalog,
            alternate: object.preset?,
            visual: object.visual,
            signatures: object.signatures,
        })
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N]> {
    let (value, remaining) = bytes
        .split_first_chunk()
        .context("truncated object signature map")?;
    *bytes = remaining;
    Ok(*value)
}

fn read_rows(bytes: &mut &[u8]) -> Result<(u32, Vec<(u64, u32)>)> {
    ensure!(
        u32::from_le_bytes(take(bytes)?) == 1,
        "unsupported signature map version"
    );
    let kind = u32::from_le_bytes(take(bytes)?);
    let count = u32::from_le_bytes(take(bytes)?) as usize;
    ensure!(count <= bytes.len() / 12, "truncated object signature map");
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        let key = u64::from_le_bytes(take(bytes)?);
        let signature = u32::from_le_bytes(take(bytes)?);
        rows.push((key, signature));
    }
    Ok((kind, rows))
}

fn first_signatures(rows: Vec<(u64, u32)>) -> Signatures {
    let mut signatures = HashMap::new();
    for (key, signature) in rows {
        signatures.entry(key).or_insert(signature);
    }
    signatures
}

fn read_table(bytes: &mut &[u8]) -> Result<(u32, Signatures)> {
    let (kind, rows) = read_rows(bytes)?;
    Ok((kind, first_signatures(rows)))
}

#[derive(Default)]
pub(crate) struct InstalledSignatures {
    object_keys: HashMap<u64, Option<u32>>,
    visuals: HashMap<u64, Option<u32>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisualBinding {
    /// The saved keys passed the required signatures.
    Stored,
    /// The native reader enters its refresh path with the primary key.
    RefreshPrimary,
    /// Mounted signature copies disagree on a value required by the row.
    Unresolved,
}

#[cfg(native_stubs)]
pub(crate) fn player_signatures() -> Result<&'static InstalledSignatures> {
    use std::sync::{Mutex, OnceLock};

    static MAPS: OnceLock<InstalledSignatures> = OnceLock::new();
    static LOAD: Mutex<()> = Mutex::new(());
    if let Some(signatures) = MAPS.get() {
        return Ok(signatures);
    }
    let _load = LOAD
        .lock()
        .map_err(|_| anyhow::anyhow!("signature map load lock was poisoned"))?;
    if let Some(signatures) = MAPS.get() {
        return Ok(signatures);
    }
    let signatures = InstalledSignatures::read(crate::resources::player_vfs()?)?;
    Ok(MAPS.get_or_init(|| signatures))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ObjnSubstitutions {
    pub(crate) matching_signatures: usize,
    pub(crate) refreshed_catalogs: usize,
    pub(crate) substitutions: Vec<(u64, Tgi)>,
    pub(crate) unresolved: usize,
    /// Groups with a row loaded through its alternate catalog.
    pub(crate) alternate_groups: HashSet<u64>,
    /// Groups with a row whose catalog path is unknown.
    pub(crate) unresolved_groups: HashSet<u64>,
}

impl ObjnSubstitutions {
    /// The verified contribution of modern OBJN groups to the save completion payload.
    pub(crate) fn confirmed_count(&self) -> Option<u32> {
        if self.unresolved != 0 {
            return None;
        }
        u32::try_from(self.substitutions.len()).ok()
    }
}

/// Reads the base-world selector tested by LoadGame before loading object groups.
pub(crate) fn world_load_version(base_world: &Package) -> Result<u16> {
    let mut headers = base_world
        .entries()
        .iter()
        .filter(|entry| entry.tgi == WORLD_LOAD_HEADER);
    let entry = headers.next().context("missing base world load header")?;
    ensure!(headers.next().is_none(), "duplicate base world load header");
    let bytes = base_world.read(entry)?;
    let version = bytes
        .first_chunk::<2>()
        .context("truncated base world load header")?;
    Ok(u16::from_le_bytes(*version))
}

/// LoadGame routes version 7 and later to the modern world group loader.
pub(crate) fn uses_modern_group_reader(world_load_version: u16) -> bool {
    world_load_version >= 7
}

/// The keys the resource manager tries for `key`: the key itself, then, for
/// a group without a top nibble, the same key with bit 27 of the group
/// flipped. No other group, type or instance stands in.
pub(super) fn installed_catalog_key(key: Tgi) -> impl Iterator<Item = Tgi> {
    let paired = (key.group & 0xf000_0000 == 0).then_some(Tgi {
        group: key.group ^ 0x0800_0000,
        ..key
    });
    std::iter::once(key).chain(paired)
}

/// The resource the manager opens for `key`, with the key it was found
/// under: the first of [`installed_catalog_key`] that `read` has.
// Only the mounted world looks a prop definition up.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn first_installed<T>(
    key: Tgi,
    mut read: impl FnMut(Tgi) -> Result<Option<T>>,
) -> Result<Option<(Tgi, T)>> {
    for candidate in installed_catalog_key(key) {
        if let Some(data) = read(candidate)? {
            return Ok(Some((candidate, data)));
        }
    }
    Ok(None)
}

pub(crate) fn audit(
    requests: &[SubstitutionRequest],
    world: &Package,
    vfs: &Vfs,
    signatures: &InstalledSignatures,
) -> Result<ObjnSubstitutions> {
    if requests.is_empty() {
        return Ok(ObjnSubstitutions::default());
    }
    let catalogs: HashMap<_, _> = world
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::OBJD)
        .map(|entry| (entry.tgi, entry))
        .collect();
    let mut catalog_status = HashMap::new();
    let mut catalog_exists = |key: Tgi| match catalog_status.entry(key) {
        std::collections::hash_map::Entry::Occupied(entry) => Ok(*entry.get()),
        std::collections::hash_map::Entry::Vacant(entry) => {
            // Resource lookup retries a catalog key in the paired group.
            for key in installed_catalog_key(key) {
                let data = if let Some(entry) = catalogs.get(&key) {
                    world.read(entry)?
                } else if let Some(resource) = vfs.get(&key) {
                    vfs.read(&resource)?
                } else {
                    continue;
                };
                objd::model_link(&data).with_context(|| format!("read catalog resource {key}"))?;
                return Ok(*entry.insert(true));
            }
            Ok(*entry.insert(false))
        }
    };
    let mut report = ObjnSubstitutions::default();
    for request in requests {
        match signatures.resolve(request, &mut catalog_exists)? {
            Resolution::Direct => report.matching_signatures += 1,
            Resolution::PrimaryRefresh => report.refreshed_catalogs += 1,
            Resolution::Alternate => {
                report.alternate_groups.insert(request.group_id);
                report.substitutions.push((request.guid, request.alternate));
            }
            Resolution::Unresolved => {
                report.unresolved_groups.insert(request.group_id);
                report.unresolved += 1;
            }
        }
    }
    Ok(report)
}

#[derive(Debug, PartialEq, Eq)]
enum Resolution {
    Direct,
    PrimaryRefresh,
    Alternate,
    Unresolved,
}

impl InstalledSignatures {
    /// Reads the catalog and visual signature maps from the mounted packages.
    pub(crate) fn read(vfs: &Vfs) -> Result<Self> {
        let mut installed = Self::default();
        for resource in vfs.iter_type(SIGNATURE_MAP) {
            let data = vfs.read(&resource)?;
            let mut bytes = data.as_ref();
            let (kind, signatures) = read_table(&mut bytes)?;
            ensure!(bytes.is_empty(), "trailing installed signature data");
            let target = match kind {
                types::OBJK => &mut installed.object_keys,
                types::VPXY => &mut installed.visuals,
                _ => continue,
            };
            for (instance, signature) in signatures {
                target
                    .entry(instance)
                    .and_modify(|prior| {
                        if *prior != Some(signature) {
                            *prior = None;
                        }
                    })
                    .or_insert(Some(signature));
            }
        }
        ensure!(
            !installed.object_keys.is_empty() && !installed.visuals.is_empty(),
            "installed object signatures are unavailable"
        );
        Ok(installed)
    }

    fn resolve(
        &self,
        request: &SubstitutionRequest,
        mut catalog_exists: impl FnMut(Tgi) -> Result<bool>,
    ) -> Result<Resolution> {
        let Some(catalog) = request.catalog.filter(|key| key.type_id == types::OBJD) else {
            return Ok(Resolution::Unresolved);
        };
        if request.alternate.type_id != types::OBJD
            || request.visual.is_some_and(|key| key.type_id != types::VPXY)
        {
            return Ok(Resolution::Unresolved);
        }
        match self.visual_binding(request.catalog, request.visual, request.signatures) {
            VisualBinding::Stored => return Ok(Resolution::Direct),
            VisualBinding::Unresolved => return Ok(Resolution::Unresolved),
            VisualBinding::RefreshPrimary => {}
        }
        if catalog_exists(catalog)? {
            return Ok(Resolution::PrimaryRefresh);
        }
        if catalog_exists(request.alternate)? {
            return Ok(Resolution::Alternate);
        }
        Ok(Resolution::Unresolved)
    }

    /// Determines whether the OBJN reader admits the saved visual or refreshes its primary key.
    pub(crate) fn visual_binding(
        &self,
        catalog: Option<Tgi>,
        visual: Option<Tgi>,
        authored: SavedSignatures,
    ) -> VisualBinding {
        let Some((object, visual)) = dependency_instances(catalog, visual) else {
            return VisualBinding::RefreshPrimary;
        };
        match (
            signature_matches(&self.object_keys, object, authored.object),
            signature_matches(&self.visuals, visual, authored.visual),
        ) {
            (Some(true), Some(true)) => VisualBinding::Stored,
            (Some(false), _) | (_, Some(false)) => VisualBinding::RefreshPrimary,
            _ => VisualBinding::Unresolved,
        }
    }
}

/// Whether the Steam 1.67 lot loader marks this object group as refreshed.
///
/// `None` when a row depends on installed signature copies that disagree or the
/// catalog path of one of its objects is unknown.
pub(crate) fn lot_was_refreshed(
    installed: &InstalledSignatures,
    group: &GroupSignatures,
    group_id: u64,
    objects: &ObjnSubstitutions,
) -> Option<bool> {
    let mut unresolved = objects.unresolved_groups.contains(&group_id);
    for &(kind, instance, authored) in &group.rows {
        let maps = if kind == types::OBJK {
            &installed.object_keys
        } else {
            &installed.visuals
        };
        match maps.get(&instance) {
            None => return Some(true),
            Some(Some(actual)) if actual.wrapping_add(1) != authored || *actual == 0 => {
                return Some(true)
            }
            Some(Some(_)) => {}
            Some(None) => unresolved = true,
        }
    }
    if objects.alternate_groups.contains(&group_id) {
        return Some(true);
    }
    (!unresolved).then_some(false)
}

/// Instances routed to the OBJK and VPXY signature maps by the version-20 reader.
fn dependency_instances(catalog: Option<Tgi>, visual: Option<Tgi>) -> Option<(u64, u64)> {
    let key = catalog?;
    match key.type_id {
        types::OBJD | types::OBJK => Some((key.instance, visual.map_or(0, |key| key.instance))),
        types::MODL | 0x03b4_c61d | 0xd304_4521 => Some((0, key.instance)),
        types::RIG | 0x00b5_52ea | 0x2da1_8f83 => Some((0, 0)),
        _ => None,
    }
}

fn signature_matches(
    signatures: &HashMap<u64, Option<u32>>,
    instance: u64,
    authored: Option<u32>,
) -> Option<bool> {
    if instance == 0 {
        return Some(true);
    }
    let Some(authored) = authored else {
        return Some(false);
    };
    match signatures.get(&instance) {
        None => Some(false),
        Some(actual) => actual.map(|actual| actual.wrapping_add(1) == authored),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oh_formats::save_objects;

    use super::*;
    use crate::{save_slot::IndexedSaveSlot, saved_world_objects};

    #[test]
    fn a_lookup_retries_the_paired_group_only_below_the_top_nibble() -> Result<()> {
        let key = |group| Tgi {
            type_id: types::OBJK,
            group,
            instance: 0x98_96f5,
        };
        let found = |present: u32, asked: u32| {
            first_installed(key(asked), |candidate| {
                Ok((candidate == key(present)).then_some(candidate.group))
            })
        };
        // The requested key wins; a miss retries with bit 27 of the group
        // flipped, in either direction.
        assert_eq!(found(0, 0)?, Some((key(0), 0)));
        assert_eq!(
            found(0x0800_0000, 0)?,
            Some((key(0x0800_0000), 0x0800_0000))
        );
        assert_eq!(
            found(0x0100_0000, 0x0900_0000)?.map(|hit| hit.0),
            Some(key(0x0100_0000))
        );
        // No other group stands in, and a group with a top nibble is exact.
        assert_eq!(found(0x0200_0000, 0)?, None);
        assert_eq!(found(0x4000_0000, 0x4800_0000)?, None);
        assert_eq!(found(0x7800_0000, 0x7000_0000)?, None);
        // A failed read is not a miss.
        assert!(first_installed(key(0), |_| -> Result<Option<()>> {
            anyhow::bail!("unreadable")
        })
        .is_err());
        Ok(())
    }

    #[test]
    fn alternate_catalog_is_used_only_after_both_native_checks_fail() -> Result<()> {
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 3,
        };
        let alternate = Tgi {
            instance: 4,
            ..catalog
        };
        let visual = Tgi {
            type_id: types::VPXY,
            instance: 5,
            ..catalog
        };
        let signs = InstalledSignatures {
            object_keys: HashMap::from([(3, Some(7))]),
            visuals: HashMap::from([(5, Some(9))]),
        };
        let mut request = SubstitutionRequest {
            guid: 1,
            group_id: 2,
            catalog: Some(catalog),
            alternate,
            visual: Some(visual),
            signatures: SavedSignatures {
                object: Some(8),
                visual: Some(10),
            },
        };
        assert_eq!(
            signs.resolve(&request, |_| panic!("direct key resolved"))?,
            Resolution::Direct
        );
        request.signatures.visual = Some(11);
        assert_eq!(
            signs.resolve(&request, |key| Ok(key == catalog))?,
            Resolution::PrimaryRefresh
        );
        assert_eq!(
            signs.resolve(&request, |key| Ok(key == alternate))?,
            Resolution::Alternate
        );
        assert_eq!(
            signs.resolve(&request, |_| Ok(false))?,
            Resolution::Unresolved
        );
        Ok(())
    }

    #[test]
    fn rejects_short_signature_rows() {
        let bytes = [1u32, types::OBJK, u32::MAX]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        assert!(read_table(&mut bytes.as_slice()).is_err());
    }

    fn group(objects: &[(u64, u32)], visuals: &[(u64, u32)]) -> Result<GroupSignatures> {
        let mut bytes = 20u32.to_le_bytes().to_vec();
        for (kind, rows) in [(types::OBJK, objects), (types::VPXY, visuals)] {
            for word in [1, kind, rows.len() as u32] {
                bytes.extend(word.to_le_bytes());
            }
            for (key, signature) in rows {
                bytes.extend(key.to_le_bytes());
                bytes.extend(signature.to_le_bytes());
            }
        }
        GroupSignatures::read(&bytes)
    }

    #[test]
    fn a_lot_is_refreshed_by_a_changed_missing_or_alternate_dependency() -> Result<()> {
        let installed = InstalledSignatures {
            object_keys: HashMap::from([(3, Some(7)), (4, None), (6, Some(0))]),
            visuals: HashMap::from([(5, Some(9))]),
        };
        let none = ObjnSubstitutions::default();
        let current = group(&[(3, 8)], &[(5, 10)])?;
        assert_eq!(
            lot_was_refreshed(&installed, &current, 1, &none),
            Some(false)
        );
        let changed = group(&[(3, 8)], &[(5, 11)])?;
        assert_eq!(
            lot_was_refreshed(&installed, &changed, 1, &none),
            Some(true)
        );
        let missing = group(&[(9, 1)], &[])?;
        assert_eq!(
            lot_was_refreshed(&installed, &missing, 1, &none),
            Some(true)
        );
        let zero = group(&[(6, 1)], &[])?;
        assert_eq!(lot_was_refreshed(&installed, &zero, 1, &none), Some(true));
        let conflicting = group(&[(4, 1)], &[])?;
        assert_eq!(lot_was_refreshed(&installed, &conflicting, 1, &none), None);
        let conflicting_and_changed = group(&[(4, 1)], &[(5, 1)])?;
        assert_eq!(
            lot_was_refreshed(&installed, &conflicting_and_changed, 1, &none),
            Some(true)
        );
        let alternate = ObjnSubstitutions {
            alternate_groups: HashSet::from([1]),
            ..ObjnSubstitutions::default()
        };
        assert_eq!(
            lot_was_refreshed(&installed, &current, 1, &alternate),
            Some(true)
        );
        assert_eq!(
            lot_was_refreshed(&installed, &current, 2, &alternate),
            Some(false)
        );
        let unknown = ObjnSubstitutions {
            unresolved_groups: HashSet::from([1]),
            ..ObjnSubstitutions::default()
        };
        assert_eq!(lot_was_refreshed(&installed, &current, 1, &unknown), None);
        Ok(())
    }

    #[test]
    fn unresolved_requests_prevent_a_confirmed_count() {
        let report = ObjnSubstitutions {
            unresolved: 1,
            ..ObjnSubstitutions::default()
        };
        assert_eq!(report.confirmed_count(), None);
    }

    #[test]
    fn base_world_selects_legacy_or_modern_group_reader_at_version_seven() -> Result<()> {
        for version in [6u16, 7, 14] {
            let mut writer = oh_dbpf::PackageWriter::new();
            writer.add(WORLD_LOAD_HEADER, &version.to_le_bytes(), false)?;
            let base = Package::from_bytes(writer.finish()?)?;
            assert_eq!(world_load_version(&base)?, version);
            assert_eq!(uses_modern_group_reader(version), version != 6);
        }
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(WORLD_LOAD_HEADER, &[14], false)?;
        assert!(world_load_version(&Package::from_bytes(writer.finish()?)?).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save, installed packages, and user content"]
    fn installed_objn_substitution_inputs() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let user = std::env::var_os("OPENHOOD_USER_DIR").context("missing user content")?;
        let install = oh_vfs::GameInstall::discover(Path::new(&game))?;
        let base_world =
            Package::open(Path::new(&user).join("InstalledWorlds/Aurora Skies.world"))?;
        let world_version = world_load_version(&base_world)?;
        assert_eq!(world_version, 14);
        assert!(uses_modern_group_reader(world_version));
        assert_eq!((saved.groups.len(), saved.objects.len()), (96, 14_247));
        assert_eq!(saved.substitution_requests.len(), 606);
        let city_hall = saved
            .objects
            .iter()
            .find(|object| object.guid == 0x2a9e_0050_b9d0_a980)
            .context("missing saved city hall")?;
        assert!(city_hall.preset.is_none());
        let check = |installation: &oh_vfs::GameInstall| {
            let vfs = Vfs::new(installation.sources().to_vec())?;
            let signatures = InstalledSignatures::read(&vfs)?;
            let deferred = super::super::deferred_scripts::inspect(
                &saved.objects,
                &graph,
                slot.active_world(),
                &vfs,
                &signatures,
            );
            assert_eq!(
                signatures.visual_binding(
                    city_hall.catalog,
                    city_hall.visual,
                    city_hall.signatures
                ),
                VisualBinding::RefreshPrimary
            );
            let substitutions = audit(
                &saved.substitution_requests,
                slot.active_world(),
                &vfs,
                &signatures,
            )?;
            Ok::<_, anyhow::Error>((substitutions, deferred))
        };
        let (base, base_deferred) = check(&install)?;
        let (player, player_deferred) = check(&install.with_user_content(Path::new(&user))?)?;
        assert_eq!(
            (
                base_deferred.unchanged,
                base_deferred.deferred.len(),
                base_deferred.unresolved
            ),
            (314, 32, 630)
        );
        assert_eq!(base_deferred.confirmed_deferred(), None);
        assert_eq!(
            (player_deferred.unchanged, player_deferred.unresolved),
            (765, 0)
        );
        assert_eq!(player_deferred.confirmed_deferred(), Some(0));
        assert_eq!(player_deferred.without_script, 211);
        assert_eq!(
            (
                base.matching_signatures,
                base.refreshed_catalogs,
                base.unresolved
            ),
            (314, 24, 0)
        );
        assert_eq!(base.substitutions.len(), 268);
        assert_eq!(base.confirmed_count(), Some(268));
        assert_eq!(
            (
                player.matching_signatures,
                player.refreshed_catalogs,
                player.unresolved
            ),
            (314, 292, 0)
        );
        assert!(player.substitutions.is_empty());
        assert_eq!(player.confirmed_count(), Some(0));
        Ok(())
    }
}
