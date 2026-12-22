//! The DLL owns the arrays. Copy once on a cache miss and resolve each
//! GEOM-local palette through the hashes of the saved Animation RIG.
use anyhow::{ensure, Context, Result};
use oh_anim::Skeleton;
use oh_formats::{
    morphs::BoneDelta,
    rcol::{Mesh, MeshPart},
};
use oh_render::preview::{prepare_mesh, Influence, PreparedMesh};
use oh_scriptcore::sim_frame::{SimArrayV1, SimMeshV1, SimModelV2};
use oh_vfs::Vfs;

use super::{
    materials::{Appearance, Material},
    pose::Rig,
};

pub(super) struct Model {
    pub rig: Rig,
    pub mesh: PreparedMesh,
    pub shaders: Vec<u32>,
    pub influences: Vec<Influence>,
    pub appearance: Appearance,
}

/// # Safety
/// The producer must lend a valid, immutable array until the end of the
/// callback. Empty arrays can also use null.
pub(super) unsafe fn slice<T>(array: &SimArrayV1<T>) -> Result<&[T]> {
    if array.len == 0 {
        return Ok(&[]);
    }
    ensure!(
        !array.data.is_null()
            && array.data.is_aligned()
            && array
                .len
                .checked_mul(size_of::<T>())
                .is_some_and(|size| size <= isize::MAX as usize),
        "invalid array in saved Sim frame"
    );
    // SAFETY: The producer lends array.len initialised elements for this callback.
    Ok(unsafe { std::slice::from_raw_parts(array.data, array.len) })
}

impl Material {
    pub fn from_stream(stream: &SimMeshV1) -> Result<Self> {
        Ok(Self {
            part: stream.part.key().context("missing assembled part key")?,
            category: stream.category,
            diffuse: stream.diffuse.key(),
            overlay: stream.overlay.key(),
        })
    }
}

/// `SimEyelashes` turns culling off in the original. `SimPetFur` does so in half of its
/// variants, and `SimPetFace` is not read yet, so both keep their back faces.
const TWO_SIDED_SHADERS: [u32; 3] = [0x9D9D_A161, 0xA78F_71C4, 0x93B2_10C6];

impl Model {
    /// The mesh parts that show their back faces.
    pub fn two_sided_parts(&self) -> Vec<usize> {
        let parts = self.shaders.iter().enumerate();
        parts
            .filter(|(_, shader)| TWO_SIDED_SHADERS.contains(shader))
            .map(|(index, _)| index)
            .collect()
    }

    /// # Safety
    /// All arrays, including the nested GEOM arrays, must remain valid for the call.
    pub unsafe fn copy(data: &SimModelV2, vfs: &Vfs) -> Result<Self> {
        let mut rig = Rig::load(vfs, data.rig.key().context("saved Sim has no rig")?)?;
        // SAFETY: The immutable arrays are owned by the current SimModelV2 visitor.
        let deltas = unsafe { slice(&data.deltas)? };
        rig.adjustments = deltas
            .iter()
            .map(|d| {
                (
                    BoneDelta {
                        hash: d.hash,
                        translation: d.translation,
                        scale: d.scale,
                        rotation: d.rotation,
                    },
                    d.weight,
                )
            })
            .collect();
        // SAFETY: The same visitor lends the immutable, original outfit bytes.
        let bytes = unsafe { slice(&data.outfit_bytes)? };
        let outfit = oh_formats::sim_presets::parse_simo(bytes)?;
        let mut appearance = Appearance {
            bytes: bytes.into(),
            character: oh_assets::game_character::from_outfit(
                vfs,
                data.outfit.key().context("missing Sim outfit key")?,
                outfit,
            )?,
            materials: Vec::new(),
        };
        let mut mesh = Mesh::default();
        let mut influences = Vec::new();
        let mut shaders = Vec::new();
        // SAFETY: Stream descriptors and their arrays are all borrowed from the same callback.
        for stream in unsafe { slice(&data.meshes)? } {
            unsafe { append(stream, &rig.skeleton, &mut mesh, &mut influences) }?;
            shaders.push(stream.shader);
            appearance.materials.push(Material::from_stream(stream)?);
        }
        let mesh = prepare_mesh(&mesh)?;
        Ok(Self {
            rig,
            mesh,
            shaders,
            influences,
            appearance,
        })
    }
}

unsafe fn append(
    stream: &SimMeshV1,
    rig: &Skeleton,
    mesh: &mut Mesh,
    influences: &mut Vec<Influence>,
) -> Result<()> {
    // SAFETY: append is called inside the synchronous borrowed-stream visitor.
    let (positions, normals, uv, indices, palette, joints, weights) = unsafe {
        (
            slice(&stream.positions)?,
            slice(&stream.normals)?,
            slice(&stream.uv)?,
            slice(&stream.indices)?,
            slice(&stream.palette)?,
            slice(&stream.joints)?,
            slice(&stream.weights)?,
        )
    };
    let count = positions.len();
    ensure!(
        count > 0
            && !indices.is_empty()
            && indices.len() % 3 == 0
            && indices.iter().all(|&value| (value as usize) < count),
        "invalid Sim triangle range"
    );
    ensure!(
        [normals.len(), uv.len(), joints.len(), weights.len()]
            .into_iter()
            .all(|n| n == 0 || n == count)
            && joints.len() == weights.len(),
        "inconsistent Sim vertex attributes"
    );
    let offset = u32::try_from(mesh.positions.len())?;
    let start = mesh.indices.len();
    for &index in indices {
        mesh.indices
            .push(offset.checked_add(index).context("Sim index overflow")?);
    }
    mesh.positions.extend_from_slice(positions);
    mesh.normals.extend_from_slice(normals);
    mesh.normals.resize(mesh.positions.len(), [0.; 3]);
    mesh.uvs.extend_from_slice(uv);
    mesh.uvs.resize(mesh.positions.len(), [0.; 2]);
    mesh.parts.push(MeshPart {
        name: stream.category,
        indices: start..mesh.indices.len(),
        flags: 0,
        materials: Vec::new(),
        textures: Vec::new(),
    });
    let rigid = u32::try_from(rig.joints().len())?;
    let joint_count = rig.joints().len() + 1;
    if weights.is_empty() {
        let binding = Influence::new([rigid; 4], [1., 0., 0., 0.], joint_count)?;
        influences.resize(mesh.positions.len(), binding);
        return Ok(());
    }
    let slots: Vec<_> = palette.iter().map(|&hash| rig.slot(hash)).collect();
    for (&joints, mut weights) in joints.iter().zip(weights.iter().copied()) {
        let mut bound = [rigid; 4];
        if weights == [0.; 4] {
            weights[0] = 1.;
        } else {
            for j in 0..4 {
                if weights[j] != 0. {
                    let slot = slots
                        .get(usize::from(joints[j]))
                        .copied()
                        .flatten()
                        .context("unresolved weighted Sim bone")?;
                    bound[j] = u32::try_from(slot)?;
                }
            }
        }
        influences.push(Influence::new(bound, weights, joint_count)?);
    }
    Ok(())
}

#[test]
fn resolves_separate_palettes_and_rejects_bad_influences() -> Result<()> {
    let rig = Skeleton::from_json(br#"{"version":1,"joints":[{"id":23,"name":"base"}]}"#)?;
    let positions = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
    let mut mesh = Mesh::default();
    let mut influences = Vec::new();
    let mut stream = SimMeshV1 {
        part: Default::default(),
        category: 3,
        shader: 0,
        diffuse: Default::default(),
        overlay: Default::default(),
        positions: positions.as_slice().into(),
        normals: [].as_slice().into(),
        uv: [].as_slice().into(),
        indices: [0, 1, 2].as_slice().into(),
        palette: [23].as_slice().into(),
        joints: [[0, 255, 255, 255]; 3].as_slice().into(),
        weights: [[1., 0., 0., 0.]; 3].as_slice().into(),
    };
    // SAFETY: All arrays point to local immutable data or promoted constants.
    unsafe {
        append(&stream, &rig, &mut mesh, &mut influences)?;
        stream.palette = [23, 30].as_slice().into();
        append(&stream, &rig, &mut mesh, &mut influences)?;
        assert_eq!(mesh.indices, [0, 1, 2, 3, 4, 5]);
        assert_eq!(influences.len(), 6);
        stream.palette = [30].as_slice().into();
        assert!(append(&stream, &rig, &mut mesh, &mut influences).is_err());
        stream.indices = [0, 1, 3].as_slice().into();
        assert!(append(&stream, &rig, &mut mesh, &mut influences).is_err());
    }
    Ok(())
}
