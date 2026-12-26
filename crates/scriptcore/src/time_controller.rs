use std::borrow::Cow;
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, rig, types};

use crate::{
    resources, save_resource_scope, saved_native_reader,
    saved_world_objects::resource_substitutions::VisualBinding,
};

type RigBytes<'a> = (Tgi, Cow<'a, [u8]>);

/// Saved Animation resources and refreshed visual bindings use the same
/// precedence for clocks and for a vehicle's rest pose.
pub(super) enum RigSource {
    SavedRig(Tgi),
    Visual {
        visual: Option<Tgi>,
        catalog: Option<Tgi>,
        binding: VisualBinding,
    },
}

impl RigSource {
    pub(super) fn new(
        rig: Option<Tgi>,
        visual: Option<Tgi>,
        catalog: Option<Tgi>,
        binding: VisualBinding,
    ) -> Self {
        match (binding, rig) {
            (VisualBinding::Stored, Some(key)) => Self::SavedRig(key),
            _ => Self::Visual {
                visual,
                catalog,
                binding,
            },
        }
    }

    fn load<'a>(
        self,
        read: impl FnMut(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
    ) -> Result<TimeController> {
        let Some((key, bytes)) = self.rig_bytes(read)? else {
            return Ok(TimeController::default());
        };
        TimeController::from_rig(key, &bytes).with_context(|| format!("read clock rig {key}"))
    }

    pub(super) fn rig_bytes<'a>(
        self,
        mut read: impl FnMut(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
    ) -> Result<Option<RigBytes<'a>>> {
        match self {
            Self::SavedRig(key) => {
                // Animation v7 clears the prior rig, then queries the RIG interface.
                if key.type_id == types::RIG {
                    return Ok(read(key)?.map(|bytes| (key, bytes)));
                }
                Ok(None)
            }
            Self::Visual {
                visual,
                catalog,
                binding,
            } => visual_rig(visual, catalog, binding, read).map(Some),
        }
    }
}

#[derive(Default)]
pub(super) struct TimeController {
    rig: Option<Tgi>,
    bones: Vec<u32>,
    periods: BTreeMap<usize, f32>,
}

impl TimeController {
    fn from_rig(key: Tgi, bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            rig: Some(key),
            bones: rig::parse(bytes)?
                .bones
                .iter()
                .map(|bone| bone.hash)
                .collect(),
            periods: BTreeMap::new(),
        })
    }

    /// Periods belong to named joints, not to the order of a rig's bone table.
    pub(super) fn rebind(&mut self, key: Tgi, bones: Option<Vec<u32>>) {
        let mut replacement = Self {
            rig: bones.as_ref().map(|_| key),
            bones: bones.unwrap_or_default(),
            periods: BTreeMap::new(),
        };
        for (&index, &period) in &self.periods {
            if let Some(hash) = self.bones.get(index) {
                if let Some(i) = replacement.bones.iter().position(|b| b == hash) {
                    replacement.periods.insert(i, period);
                }
            }
        }
        *self = replacement;
    }

    pub(super) fn set_period(&mut self, bone: u32, period: f32) -> Result<()> {
        let Some(index) = self.bones.iter().position(|&hash| hash == bone) else {
            return Ok(());
        };
        ensure!(
            period.is_finite() && period != 0.0,
            "invalid rotation period"
        );
        self.periods.insert(index, period);
        Ok(())
    }

    pub(super) fn frame_tracks(
        &self,
        guid: u64,
        seconds: f32,
        tracks: &mut Vec<crate::clock_frame::ClockTrackV1>,
    ) {
        let Some(rig) = self.rig else { return };
        for (&index, &period) in &self.periods {
            if let Some(rotation) = Self::rotation(period, seconds) {
                tracks.push(crate::clock_frame::ClockTrackV1 {
                    guid,
                    rig_group: rig.group,
                    rig_instance: rig.instance,
                    bone: self.bones[index],
                    rotation,
                });
            }
        }
    }

    pub(super) fn rotation_at(&self, bone: u32, world_seconds: f32) -> Option<[f32; 4]> {
        let index = self.bones.iter().position(|&hash| hash == bone)?;
        Self::rotation(*self.periods.get(&index)?, world_seconds)
    }

    fn rotation(period: f32, world_seconds: f32) -> Option<[f32; 4]> {
        let half_angle =
            (1.0 / period) * (world_seconds * (1.0 / 60.0)) * -std::f32::consts::TAU / 2.0;
        if !half_angle.is_finite() {
            return None;
        }
        let (z, w) = half_angle.sin_cos();
        Some([0.0, 0.0, z, w])
    }
}

pub(super) fn catalog_proxy<'a>(
    catalog: Tgi,
    read: &mut impl FnMut(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<Tgi> {
    // Trees and street lamps of a world name their OBJK directly.
    let key = if catalog.type_id == types::OBJK {
        catalog
    } else {
        let bytes =
            read(catalog)?.with_context(|| format!("missing catalog resource {catalog}"))?;
        objd::parse(&bytes)?
            .model_link
            .context("catalog has no model reference")?
    };
    if key.type_id == types::OBJK {
        let bytes = read(key)?.with_context(|| format!("missing object key {key}"))?;
        return objd::parse_objk(&bytes)?.context("object key has no visual proxy");
    }
    Ok(key)
}

fn visual_rig<'a>(
    visual: Option<Tgi>,
    catalog: Option<Tgi>,
    binding: VisualBinding,
    mut read: impl FnMut(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<RigBytes<'a>> {
    let proxy = match binding {
        VisualBinding::Stored => visual.context("object has no stored visual resource")?,
        VisualBinding::RefreshPrimary => {
            catalog_proxy(catalog.context("object has no primary catalog")?, &mut read)?
        }
        VisualBinding::Unresolved => bail!("could not resolve saved visual dependencies"),
    };
    // A library lot can name the model itself. The Model component keeps the
    // group and the instance of such a key and always reads the proxy there.
    let proxy = match proxy.type_id {
        types::MODL => Tgi {
            type_id: types::VPXY,
            ..proxy
        },
        _ => proxy,
    };
    let bytes = read(proxy)?.with_context(|| format!("missing visual resource {proxy}"))?;
    let (key, bytes) = if proxy.type_id == types::VPXY {
        let references = objd::parse_vpxy_references(&bytes)?;
        let mut rigs = references
            .iter()
            .filter(|reference| reference.key.type_id == types::RIG)
            .map(|reference| reference.key);
        let rig = rigs.next().context("visual proxy has no rig")?;
        ensure!(
            rigs.all(|other| other == rig),
            "visual proxy has multiple rigs"
        );
        let bytes = read(rig)?.with_context(|| format!("missing rig {rig}"))?;
        (rig, bytes)
    } else {
        (proxy, bytes)
    };
    ensure!(key.type_id == types::RIG, "unsupported rig visual {key}");
    Ok((key, bytes))
}

pub(crate) fn create(guid: u64) {
    let Some((reader, source)) = saved_native_reader::object_time_controller_source(guid) else {
        return;
    };
    let result = source.load(|key| {
        if let Some(bytes) =
            save_resource_scope::with_resource(&key, |bytes| Ok(Cow::Owned(bytes.to_vec())))?
        {
            return Ok(Some(bytes));
        }
        let vfs = resources::player_vfs()?;
        vfs.find(&key).map(|entry| vfs.read(&entry)).transpose()
    });
    match result {
        Ok(controller) => {
            saved_native_reader::install_time_controller(reader, guid, controller);
        }
        Err(error) => {
            saved_native_reader::record_unimplemented("Animation_CreateTimeController");
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot initialize clock on object {guid:016X}: {error:#}"
            );
        }
    }
}

pub(crate) fn set_bone_rotation(guid: u64, bone: u32, period: f32) {
    if let Some(Err(error)) = saved_native_reader::set_time_controller_period(guid, bone, period) {
        saved_native_reader::record_unimplemented("Animation_SetBoneTimeRotation");
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot register clock bone {bone:08X} on object {guid:016X}: {error:#}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trees and street lamps of a world name their OBJK as the catalog.
    #[test]
    fn a_catalog_that_is_an_object_key_names_its_model() -> Result<()> {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let model = key(types::MODL, 5);
        let data = crate::object_factory::tests::objk_naming(&[], "modelKey", model);
        let catalog = key(types::OBJK, 4);
        let found = catalog_proxy(catalog, &mut |key| {
            Ok((key == catalog).then(|| Cow::Owned(data.clone())))
        })?;
        assert_eq!(found, model);
        Ok(())
    }

    #[test]
    fn a_saved_rig_and_a_direct_model_share_the_resource_reader() -> Result<()> {
        let key = Tgi {
            type_id: types::RIG,
            group: 5,
            instance: 17,
        };
        let proxy = Tgi {
            type_id: types::VPXY,
            ..key
        };
        for source in [
            RigSource::new(Some(key), Some(proxy), None, VisualBinding::Stored),
            RigSource::new(None, Some(key), None, VisualBinding::Stored),
        ] {
            let loaded = source.rig_bytes(|requested| {
                assert_eq!(requested, key);
                Ok(Some(Cow::Borrowed(&[3, 5, 7])))
            })?;
            let (id, bytes) = loaded.unwrap();
            assert_eq!(id, key);
            assert_eq!(bytes.as_ref(), [3, 5, 7]);
        }
        let invalid = RigSource::new(Some(proxy), Some(key), None, VisualBinding::Stored);
        assert!(invalid.rig_bytes(|_| unreachable!())?.is_none());
        Ok(())
    }

    /// A clock of a library lot names its model, not the proxy.
    #[test]
    fn a_visual_that_names_a_model_is_read_through_the_proxy_of_that_model() {
        let model = Tgi {
            type_id: types::MODL,
            group: 0x7000_0001,
            instance: 9,
        };
        let source = RigSource::new(None, Some(model), None, VisualBinding::Stored);
        let mut requests = Vec::new();
        let loaded = source.rig_bytes(|key| {
            requests.push(key);
            Ok(None)
        });
        assert!(loaded.is_err(), "there is no proxy to read");
        let proxy = Tgi {
            type_id: types::VPXY,
            ..model
        };
        assert_eq!(requests, [proxy]);
    }

    #[test]
    fn missing_saved_rig_clears_tracks_without_loading_the_header_proxy() -> Result<()> {
        let rig = Tgi {
            type_id: types::RIG,
            group: 1,
            instance: 9,
        };
        let proxy = Tgi {
            type_id: types::VPXY,
            ..rig
        };
        let source = RigSource::new(Some(rig), Some(proxy), None, VisualBinding::Stored);
        let mut requests = Vec::new();
        let mut controller = source.load(|key| {
            requests.push(key);
            Ok(None)
        })?;
        assert_eq!(requests, [rig]);
        controller.set_period(0x257e_78e0, 60.)?;
        assert_eq!(controller.rotation_at(0x257e_78e0, 900.), None);
        Ok(())
    }

    #[test]
    fn time_controller_replaces_the_track_for_a_known_bone() -> Result<()> {
        let mut controller = TimeController {
            rig: None,
            bones: vec![3, 7],
            periods: BTreeMap::new(),
        };
        controller.set_period(11, 60.0)?;
        assert!(controller.periods.is_empty());
        controller.set_period(7, 60.0)?;
        let quarter_turn = controller.rotation_at(7, 900.0).unwrap();
        let quarter = std::f32::consts::FRAC_1_SQRT_2;
        assert!((quarter_turn[2] + quarter).abs() < 0.000001);
        assert!((quarter_turn[3] - quarter).abs() < 0.000001);
        assert_eq!(controller.rotation_at(3, 900.0), None);
        assert!(controller.set_period(7, 0.0).is_err());
        controller.set_period(7, 720.0)?;
        assert_eq!(controller.periods, [(1, 720.0)].into());
        assert_eq!(controller.rotation_at(7, 10800.0), Some(quarter_turn));
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game and P01 Aurora Skies save"]
    fn time_controller_resolves_city_hall_and_wall_clock_rigs() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = oh_formats::save_objects::parse(&bytes)?;
        let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
        let city_hall = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0x2a9e_0050_b9d0_a980)
            .context("P01 City Hall is missing")?;
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game root")?;
        let install =
            oh_vfs::GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = oh_vfs::Vfs::new(install.sources().to_vec())?;
        let mut read = |key| {
            if let Some(entry) = slot
                .active_world()
                .entries()
                .iter()
                .find(|entry| entry.tgi == key)
            {
                return slot
                    .active_world()
                    .read(entry)
                    .map(Some)
                    .map_err(Into::into);
            }
            vfs.get(&key).map(|entry| vfs.read(&entry)).transpose()
        };
        let authored = city_hall.visual.context("City Hall has no saved visual")?;
        assert!(read(authored)?.is_none());
        assert_eq!(city_hall.preset, None);
        let primary = city_hall
            .catalog
            .context("City Hall has no saved catalog")?;
        let from_catalog = catalog_proxy(primary, &mut read)?;
        assert_eq!(
            from_catalog,
            Tgi {
                group: 1,
                ..authored
            }
        );
        let signatures =
            crate::saved_world_objects::resource_substitutions::InstalledSignatures::read(&vfs)?;
        let binding =
            signatures.visual_binding(city_hall.catalog, city_hall.visual, city_hall.signatures);
        assert_eq!(binding, VisualBinding::RefreshPrimary);
        let alarm = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0xae66_0050_4bbb_9fe0)
            .context("missing P01 alarm clock")?;
        assert_eq!(
            signatures.visual_binding(alarm.catalog, alarm.visual, alarm.signatures),
            VisualBinding::Stored
        );
        assert!(read(alarm.visual.context("missing OBJN header key")?)?.is_none());
        let key = alarm
            .animation_rig
            .context("missing saved Animation RigKey")?;
        assert_eq!(
            key,
            Tgi {
                type_id: types::RIG,
                group: 0,
                instance: 0x47fe_78d4_10d2_4705
            }
        );
        let mut alarm_clock = RigSource::new(
            alarm.animation_rig,
            alarm.visual,
            alarm.catalog,
            VisualBinding::Stored,
        )
        .load(&mut read)?;
        assert_eq!(alarm_clock.bones.len(), 7);
        let minute = 0x257e_78e0;
        let hour = 0x4ee4_847a;
        assert_eq!(&alarm_clock.bones[5..], &[hour, minute]);
        alarm_clock.set_period(minute, 60.)?;
        alarm_clock.set_period(hour, 720.)?;
        let mut tracks = Vec::new();
        alarm_clock.frame_tracks(alarm.guid, 900., &mut tracks);
        assert_eq!(tracks.len(), 2);
        for track in tracks {
            assert_eq!(
                (track.guid, track.rig_group, track.rig_instance),
                (alarm.guid, key.group, key.instance)
            );
            assert_eq!(
                Some(track.rotation),
                alarm_clock.rotation_at(track.bone, 900.)
            );
        }
        let quarter = std::f32::consts::FRAC_1_SQRT_2;
        for (bone, seconds) in [(minute, 900.), (hour, 10_800.)] {
            let [x, y, z, w] = alarm_clock
                .rotation_at(bone, seconds)
                .context("missing saved clock track")?;
            assert_eq!([x, y], [0., 0.]);
            assert!((z + quarter).abs() < 1e-6 && (w - quarter).abs() < 1e-6);
        }
        let mut controller =
            RigSource::new(None, city_hall.visual, city_hall.catalog, binding).load(read)?;
        assert_eq!(controller.bones.len(), 13);
        let hands = [(629045472, 60.0), (1323598970, 720.0)];
        for (hash, period) in hands {
            controller.set_period(hash, period)?;
            assert!(controller.rotation_at(hash, 900.0).is_none());
        }
        assert!(controller.periods.is_empty());
        for instance in [0x379, 0x57a] {
            let catalog = Tgi {
                type_id: types::OBJD,
                group: 0,
                instance,
            };
            let mut controller =
                RigSource::new(None, None, Some(catalog), VisualBinding::RefreshPrimary)
                    .load(read)?;
            for (hash, period) in hands {
                controller.set_period(hash, period)?;
                assert!(controller.rotation_at(hash, 900.0).is_some());
            }
            assert_eq!(controller.periods.len(), 2);
            assert!(
                RigSource::new(None, Some(authored), Some(catalog), VisualBinding::Stored)
                    .load(read)
                    .is_err()
            );
        }
        Ok(())
    }
}
