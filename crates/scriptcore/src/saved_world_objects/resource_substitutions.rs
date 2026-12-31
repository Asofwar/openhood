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
use crate::manager_key;

const SIGNATURE_MAP: u32 = 0x94c5_d14a;
/// A design of one object, which its Model component refers to.
pub(crate) const DESIGN_PRESET: u32 = 0x044a_e110;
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
    pub(super) object: Option<u32>,
    pub(super) visual: Option<u32>,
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
            // Older OpenHood saves hold the key of a design here.
            alternate: object.preset.filter(|key| key.type_id != DESIGN_PRESET)?,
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
    pub(super) object_keys: HashMap<u64, Option<u32>>,
    pub(super) visuals: HashMap<u64, Option<u32>>,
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
            for key in manager_key::candidates(key) {
                let data = if let Some(entry) = catalogs.get(&key) {
                    Some(world.read(entry)?)
                } else if let Some(resource) = vfs.get(&key) {
                    // A key that a patch only removes still exists.
                    let removed = vfs.is_removed(&resource)?;
                    (!removed).then(|| vfs.read(&resource)).transpose()?
                } else {
                    continue;
                };
                if let Some(data) = data {
                    objd::model_link(&data)
                        .with_context(|| format!("read catalog resource {key}"))?;
                }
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

/// Gives every object of an accepted substitution its alternate product.
///
/// The keys and signatures of the row describe the missing one, so the object
/// is refreshed from its new catalog like any other changed object.
#[cfg(native_stubs)]
pub(crate) fn substitute(objects: &mut [SavedWorldObject], report: &ObjnSubstitutions) {
    let alternates: HashMap<_, _> = report.substitutions.iter().copied().collect();
    for object in objects {
        if let Some(&alternate) = alternates.get(&object.guid) {
            object.catalog = Some(alternate);
            object.signatures = SavedSignatures::default();
        }
    }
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

/// A container without the rows whose resource has changed since they were
/// written. Loading refreshed their objects and marked the lot, which resets its
/// Sims. A saved lot has only current rows, so that happens once.
///
/// An object without a row is refreshed again, but does not mark the lot.
pub(crate) fn without_stale_rows(
    installed: &InstalledSignatures,
    container: &[u8],
) -> Result<Vec<u8>> {
    let mut rest = container;
    let version = take::<4>(&mut rest)?;
    let mut out = version.to_vec();
    if u32::from_le_bytes(version) != 20 {
        return Ok(container.to_vec());
    }
    for maps in [&installed.object_keys, &installed.visuals] {
        let table = rest;
        let (_, mut rows) = read_rows(&mut rest)?;
        rows.retain(|&(instance, authored)| match maps.get(&instance) {
            None => false,
            // Mounted copies disagree, so nothing shows that the row is stale.
            Some(None) => true,
            Some(Some(actual)) => *actual != 0 && actual.wrapping_add(1) == authored,
        });
        out.extend_from_slice(&table[..8]);
        out.extend(u32::try_from(rows.len())?.to_le_bytes());
        for (instance, signature) in rows {
            out.extend(instance.to_le_bytes());
            out.extend(signature.to_le_bytes());
        }
    }
    out.extend_from_slice(rest);
    Ok(out)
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

    #[cfg(native_stubs)]
    #[test]
    fn a_catalog_that_a_patch_removed_still_counts_as_the_primary_one() -> Result<()> {
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 3,
        };
        let request = SubstitutionRequest {
            guid: 1,
            group_id: 2,
            catalog: Some(catalog),
            alternate: Tgi {
                instance: 4,
                ..catalog
            },
            visual: None,
            signatures: SavedSignatures::default(),
        };
        let root = tempfile::tempdir()?;
        let path = root.path().join("patch.package");
        std::fs::write(&path, crate::object_audio::tests::marker_package(catalog)?)?;
        let vfs = Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        assert!(vfs.is_removed(&vfs.get(&catalog).context("missing key")?)?);

        let world = Package::from_bytes(oh_dbpf::PackageWriter::new().finish()?)?;
        let report = audit(&[request], &world, &vfs, &InstalledSignatures::default())?;
        assert_eq!((report.refreshed_catalogs, report.unresolved), (1, 0));
        assert_eq!(report.confirmed_count(), Some(0));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn only_a_missing_product_gives_way_to_the_alternate_one() -> Result<()> {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let [installed, gone, other] = [3, 4, 5].map(|instance| key(types::OBJD, instance));
        let visual = key(types::VPXY, 9);
        let root = tempfile::tempdir()?;
        let path = root.path().join("catalog.package");
        std::fs::write(
            &path,
            crate::object_audio::tests::marker_package(installed)?,
        )?;
        let vfs = Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        let world = Package::from_bytes(oh_dbpf::PackageWriter::new().finish()?)?;
        let signatures = InstalledSignatures {
            object_keys: HashMap::from([(4, Some(7))]),
            visuals: HashMap::from([(9, Some(9))]),
        };

        // The authored signature 8 matches the installed 7 of the product.
        let rows = [
            (gone, installed, None),
            (installed, other, None),
            (gone, other, None),
            (gone, installed, Some(8)),
        ];
        let mut objects = Vec::new();
        for (guid, (catalog, alternate, object)) in (1..).zip(rows) {
            let mut row = saved_world_objects::tests::recorded(&[])?;
            row.guid = guid;
            row.catalog = Some(catalog);
            row.preset = Some(alternate);
            row.visual = Some(visual);
            row.signatures = SavedSignatures {
                object,
                visual: Some(10),
            };
            objects.push(row);
        }
        let requests: Vec<_> = (objects.iter())
            .filter_map(SubstitutionRequest::from_object)
            .collect();
        let report = audit(&requests, &world, &vfs, &signatures)?;
        assert_eq!(report.substitutions, [(1, installed)]);
        assert_eq!(
            (
                report.matching_signatures,
                report.refreshed_catalogs,
                report.unresolved
            ),
            (1, 1, 1)
        );

        substitute(&mut objects, &report);
        let products: Vec<_> = objects.iter().filter_map(|object| object.catalog).collect();
        assert_eq!(products, [installed, installed, gone, gone]);
        let binding = |object: &SavedWorldObject| {
            signatures.visual_binding(object.catalog, object.visual, object.signatures)
        };
        assert_eq!(binding(&objects[0]), VisualBinding::RefreshPrimary);
        assert_eq!(binding(&objects[3]), VisualBinding::Stored);
        Ok(())
    }

    #[test]
    fn a_saved_container_has_no_row_of_a_changed_resource() -> Result<()> {
        let table = |kind: u32, rows: &[(u64, u32)]| {
            let mut data = [1, kind, rows.len() as u32].map(u32::to_le_bytes).concat();
            for (instance, signature) in rows {
                data.extend(instance.to_le_bytes());
                data.extend(signature.to_le_bytes());
            }
            data
        };
        let container = |objects: &[_], visuals: &[_]| {
            let tables = [table(types::OBJK, objects), table(types::VPXY, visuals)];
            [&20u32.to_le_bytes()[..], &tables.concat(), &[9; 5]].concat()
        };
        let installed = InstalledSignatures {
            object_keys: HashMap::from([(1, Some(7)), (2, Some(7)), (3, None)]),
            visuals: HashMap::from([(5, Some(9)), (6, Some(0))]),
        };
        // Instance 2 has changed, 3 is ambiguous, 4 and 6 have no signature.
        let old = container(&[(1, 8), (2, 6), (3, 1), (4, 1)], &[(5, 10), (6, 1)]);
        let new = without_stale_rows(&installed, &old)?;
        assert_eq!(new, container(&[(1, 8), (3, 1)], &[(5, 10)]));

        let refreshed = |bytes: &[u8]| {
            let group = GroupSignatures::read(bytes)?;
            let objects = ObjnSubstitutions::default();
            Ok::<_, anyhow::Error>(lot_was_refreshed(&installed, &group, 1, &objects))
        };
        assert_eq!(refreshed(&old)?, Some(true));
        assert_eq!(refreshed(&new)?, None, "only the ambiguous row is left");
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
        // The game wrote the save with the patches of its packs mounted: the
        // signatures of the requests agree with the patched catalog.
        assert_eq!(
            (
                base_deferred.unchanged,
                base_deferred.kept.len(),
                base_deferred.unresolved
            ),
            (287, 32, 630)
        );
        assert_eq!(
            (player_deferred.unchanged, player_deferred.unresolved),
            (738, 0)
        );
        assert_eq!(player_deferred.kept, []);
        assert_eq!(player_deferred.without_script, 211);
        assert_eq!(
            (
                base.matching_signatures,
                base.refreshed_catalogs,
                base.unresolved
            ),
            (338, 0, 0)
        );
        assert_eq!(base.substitutions.len(), 268);
        assert_eq!(base.confirmed_count(), Some(268));
        assert_eq!(
            (
                player.matching_signatures,
                player.refreshed_catalogs,
                player.unresolved
            ),
            (338, 268, 0)
        );
        assert!(player.substitutions.is_empty());
        assert_eq!(player.confirmed_count(), Some(0));
        Ok(())
    }
}
