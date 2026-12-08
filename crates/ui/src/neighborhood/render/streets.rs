use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};
use glam::Vec2;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, GpuMesh, PixelLayout, PreparedTexture, PreviewRenderer,
};
use oh_world::streets::{StreetKind, StreetNetwork, StreetRoute};

pub(super) struct StreetLayer {
    pub(super) mesh: GpuMesh,
    pub(super) bytes: usize,
}

pub(super) fn surfaces(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    network: &StreetNetwork,
    budget: usize,
) -> Result<Option<StreetLayer>> {
    let styles = [
        (StreetKind::Road, 4.4, -0.06, [48, 55, 61, 255]),
        (StreetKind::Sidewalk, 1.2, -0.04, [133, 137, 120, 255]),
        (StreetKind::Crossing, 0.8, -0.025, [215, 213, 170, 255]),
    ];
    let mut mesh = Mesh::default();
    let mut colors = Vec::new();
    for (kind, width, height, color) in styles {
        let first = mesh.indices.len();
        let mut lines = BTreeSet::new();
        for (edge, _) in network.edges().filter(|(edge, _)| edge.kind == kind) {
            let [a, b] = [edge.from.min(edge.to), edge.from.max(edge.to)];
            if lines.insert([a, b]) {
                let from = point(network, a)?;
                let to = point(network, b)?;
                if kind == StreetKind::Crossing {
                    for start in [0.08, 0.27, 0.46, 0.65, 0.84] {
                        ribbon(
                            &mut mesh,
                            from.lerp(to, start),
                            from.lerp(to, start + 0.085),
                            width * 1.5,
                            height,
                        );
                    }
                } else {
                    ribbon(&mut mesh, from, to, width, height);
                }
            }
        }
        if mesh.indices.len() > first {
            add_part(&mut mesh, first);
            colors.push(color);
        }
    }
    upload(gpu, preview, &mesh, &colors, budget)
}

pub(super) fn highlight(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    network: &StreetNetwork,
    route: &StreetRoute,
    budget: usize,
) -> Result<Option<StreetLayer>> {
    let mut mesh = Mesh::default();
    for link in route.nodes.windows(2) {
        ribbon(
            &mut mesh,
            point(network, link[0])?,
            point(network, link[1])?,
            0.72,
            0.055,
        );
    }
    if !mesh.indices.is_empty() {
        add_part(&mut mesh, 0);
    }
    upload(gpu, preview, &mesh, &[[246, 181, 74, 255]], budget)
}

fn point(network: &StreetNetwork, id: u32) -> Result<Vec2> {
    let node = network
        .node(id)
        .context("street mesh refers to an unknown node")?;
    Ok(Vec2::from_array(node.xz_cm.map(|cm| cm as f32 / 100.)))
}

fn ribbon(mesh: &mut Mesh, from: Vec2, to: Vec2, width: f32, height: f32) {
    let start = mesh.positions.len() as u32;
    let offset = (to - from).normalize_or_zero().perp() * (width * 0.5);
    mesh.positions.extend(
        [from + offset, from - offset, to - offset, to + offset]
            .map(|point| [point.x, height, point.y]),
    );
    mesh.normals.extend([[0., 1., 0.]; 4]);
    mesh.uvs.extend([[0., 0.]; 4]);
    mesh.indices
        .extend([start, start + 2, start + 1, start, start + 3, start + 2]);
}

fn add_part(mesh: &mut Mesh, first: usize) {
    mesh.parts.push(MeshPart {
        name: mesh.parts.len() as u32,
        indices: first..mesh.indices.len(),
        flags: 0,
        materials: Vec::new(),
        textures: Vec::new(),
    });
}

fn upload(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    mesh: &Mesh,
    colors: &[[u8; 4]],
    budget: usize,
) -> Result<Option<StreetLayer>> {
    if mesh.parts.is_empty() {
        return Ok(None);
    }
    let mesh = prepare_mesh(mesh)?;
    let bytes = mesh.buffer_bytes() + colors.len() * 4;
    ensure!(bytes <= budget, "street surface budget exhausted");
    let images: Vec<_> = colors
        .iter()
        .map(|color| PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: color.to_vec(),
        })
        .collect();
    let materials = preview.upload_images(gpu.0, gpu.1, &images);
    let assignments: Vec<_> = (0..mesh.parts.len()).map(Some).collect();
    let mesh = preview.upload(gpu.0, &mesh, &materials, &assignments)?;
    Ok(Some(StreetLayer { mesh, bytes }))
}
