use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_anim::ObjectSkin;
use oh_dbpf::Tgi;
use oh_formats::{
    rcol,
    rig::{self, Bone, Rig},
    types,
};
use oh_vfs::{GameInstall, Vfs};
use std::{env, path::Path};

#[test]
fn a_mesh_rests_only_where_the_rig_leaves_it() {
    let rests = |translation| {
        let rig = Rig {
            major: 4,
            minor: 2,
            name: "lamp".into(),
            bones: vec![Bone {
                name: "lamp".into(),
                hash: 7,
                parent: None,
                opposite: None,
                flags: 0,
                translation,
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                scale_shear: None,
                inverse_bind: None,
            }],
        };
        let skin = rcol::MeshSkin {
            palette: vec![rcol::SkinJoint {
                hash: 7,
                inverse_bind: [[1., 0., 0., 0.], [0., 1., 0., -2.], [0., 0., 1., 0.]],
            }],
            influences: vec![([0; 4], [0.6, 0.4, 0., 0.])],
            float_weights: true,
        };
        let skin = ObjectSkin::bind(skin, &rig).unwrap();
        skin.rests_at([[1., 2., 3.]].into_iter()).unwrap()
    };
    assert!(rests([0., 2., 0.]));
    assert!(!rests([0., 2.1, 0.]));
}

#[test]
#[ignore = "requires installed Steam game content and P01 user profile"]
fn authored_alarm_skin_rotates_only_the_hands_about_the_saved_rig_pivot() -> Result<()> {
    let game = env::var_os("OPENHOOD_GAME_DIR").context("missing game path")?;
    let install = GameInstall::discover_with_user_content(Path::new(&game), None)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let read = |key| {
        vfs.get(&key)
            .context("missing resource")
            .and_then(|r| vfs.read(&r))
    };
    let model = read(Tgi {
        type_id: types::MODL,
        group: 1,
        instance: 0x7f15c1,
    })?;
    let rig_bytes = read(Tgi {
        type_id: types::RIG,
        group: 0,
        instance: 0x47fe_78d4_10d2_4705,
    })?;
    let rig = rig::parse(&rig_bytes)?;
    let graph = rcol::parse(&model)?;
    let lod = graph
        .lods()?
        .into_iter()
        .find(|lod| lod.target.type_id == types::MLOD && lod.target.group == 0)
        .context("missing original normal-detail mesh")?;
    let mesh = graph.decode_lod(&lod, |k| read(k).ok())?;
    let raw = graph.decode_lod_skin(&lod, |k| read(k).ok())?;
    let minute = 0x257e_78e0;
    let hour = 0x4ee4_847a;
    assert_eq!(
        raw.palette.iter().map(|j| j.hash).collect::<Vec<_>>(),
        [minute, 0xcd68_f001, hour]
    );
    let skin = ObjectSkin::bind(raw, &rig)?;
    let neutral = skin.palette(&[])?;
    let clock_rotation = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2);
    let posed = skin.palette(&[(minute, clock_rotation.to_array())])?;
    let pivot = Vec3::new(0., 0.079145, 0.032191);
    let mut counts = [0; 4];
    assert_eq!(mesh.positions.len(), skin.influences().len());
    for (i, &(j, w)) in skin.influences().iter().enumerate() {
        if w == [0.; 4] {
            counts[3] += 1;
            continue;
        }
        assert_eq!(w, [1., 0., 0., 0.]);
        let joint = j[0] as usize;
        counts[joint] += 1;
        let rest_pos = Vec3::from_array(mesh.positions[i]);
        let rest_n = Vec3::from_array(mesh.normals[i]);
        let neutral = Mat4::from_cols_array_2d(&neutral[joint]);
        let transform = Mat4::from_cols_array_2d(&posed[joint]);
        assert!(neutral
            .transform_point3(rest_pos)
            .abs_diff_eq(rest_pos, 1e-6));
        let (point, normal) = if joint == 0 {
            (
                pivot + clock_rotation * (rest_pos - pivot),
                clock_rotation * rest_n,
            )
        } else {
            (rest_pos, rest_n)
        };
        assert!(transform
            .transform_point3(rest_pos)
            .abs_diff_eq(point, 1e-6));
        assert!(transform
            .inverse()
            .transpose()
            .transform_vector3(rest_n)
            .abs_diff_eq(normal, 1e-6));
    }
    assert_eq!(counts, [19, 388, 19, 4]);
    Ok(())
}
