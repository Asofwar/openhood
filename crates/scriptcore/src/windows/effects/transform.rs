//! Message 0x14 composes local affine transformations in procedure order.
//! Window coordinates are centred before applying them, then translated to
//! the centre of the actual area. Depth is preserved across the hierarchy.

use super::*;

type Vector = [f32; 3];

#[derive(Clone, Copy)]
pub(in crate::windows) struct Transform {
    rows: [Vector; 3],
    offset: Vector,
}

fn cross([a, b, c]: Vector, [x, y, z]: Vector) -> Vector {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

impl Transform {
    pub(in crate::windows) fn identity() -> Self {
        Self {
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            offset: [0.0; 3],
        }
    }

    pub(in crate::windows) fn point(&self, [x, y, z]: Vector) -> Vector {
        let [a, b, c] = self.rows;
        std::array::from_fn(|i| (x * a[i] + self.offset[i]) + y * b[i] + z * c[i])
    }

    pub(in crate::windows) fn append(&mut self, mut local: Transform) {
        self.offset = local.point(self.offset);
        local.offset = [0.0; 3];
        self.rows = self.rows.map(|row| local.point(row));
    }

    fn rotate(&mut self, axis: Vector, angle: f32) {
        let nonzero = axis.map(|v| v.abs() > f32::EPSILON);
        let (s, c) = angle.to_radians().sin_cos();
        let mut rows = self.rows.iter_mut().chain([&mut self.offset]);
        match nonzero.iter().filter(|&&set| set).count() {
            0 => {}
            1 => {
                // A single nonzero component selects a coordinate plane.
                let index = if nonzero[0] {
                    0
                } else if nonzero[1] {
                    1
                } else {
                    2
                };
                let (a, b) = ((index + 1) % 3, (index + 2) % 3);
                for row in rows {
                    (row[a], row[b]) = (row[a] * c + row[b] * s, row[b] * c - row[a] * s);
                }
            }
            _ => {
                let length = axis.iter().map(|v| v * v).sum::<f32>().sqrt();
                let axis = axis.map(|v| v / length);
                for row in &mut rows {
                    let dot = axis[0] * row[0] + axis[1] * row[1] + axis[2] * row[2];
                    let perp = cross(axis, *row);
                    *row = std::array::from_fn(|i| {
                        row[i] * c + perp[i] * s + axis[i] * dot * (1.0 - c)
                    });
                }
            }
        }
    }

    fn inverse(&self) -> Self {
        let [a, b, c] = self.rows;
        let cofactors = [cross(b, c), cross(c, a), cross(a, b)];
        let [x, y, z] = cofactors[0];
        let det = (z * a[2] + y * a[1]) + x * a[0];
        let mut out = Self {
            rows: std::array::from_fn(|i| std::array::from_fn(|j| cofactors[j][i] / det)),
            offset: [0.0; 3],
        };
        out.offset = out.point(self.offset.map(|v| -v));
        out
    }
}

impl Window {
    /// A new plain window can use its zero physical rectangle. It cannot
    /// stand in for a placement that still depends on the parent's bounds.
    fn transform_area(&self) -> Option<[f32; 4]> {
        let mut area = self.physical_area()?;
        if self.actual.is_none() && self.procedures {
            if self.layouts.is_empty() {
                return None;
            }
            for layout in &self.layouts {
                layout.apply(None, &mut area)?;
            }
        }
        Some(area)
    }
}

impl WindowRegistry {
    /// Maps the top-left-based drawing space into the parent's coordinate system.
    pub(in crate::windows) fn local_transform(
        &self,
        handle: u32,
        window: &Window,
        [left, top, right, bottom]: [f32; 4],
        parent: Option<Transform>,
    ) -> Transform {
        let mut transform = self.transform(handle, window);
        let origin = [(left - right) * 0.5, (top - bottom) * 0.5, 0.0];
        transform.offset = transform.point(origin);
        transform.offset[0] += (right + left) * 0.5;
        transform.offset[1] += (bottom + top) * 0.5;
        // A renderer attachment supplies a fresh absolute screen point. Its
        // parent may itself have moved since the simulation pass.
        if let Some([x, y]) = self.anchors.get(&handle).and_then(|anchors| anchors.origin) {
            let point = [x, y, 0.];
            transform.offset = parent.map_or(point, |world| world.inverse().point(point));
        }
        transform
    }

    fn transform(&self, handle: u32, window: &Window) -> Transform {
        let mut transform = Transform::identity();
        for id in window.effect_ids() {
            let effect = &self.effects.objects[&id];
            let t = effect.run.value;
            match effect.fields.target {
                Target::Glide([dx, dy]) => {
                    transform.offset[0] += dx * t;
                    transform.offset[1] += dy * t;
                }
                Target::Inflate(scale) => {
                    let factor = 1.0 + (scale - 1.0) * t;
                    for row in transform.rows.iter_mut().chain([&mut transform.offset]) {
                        row[0] *= factor;
                        row[1] *= factor;
                    }
                }
                Target::Rotate { axis, angle } => transform.rotate(axis, angle * t),
                _ => {}
            }
        }
        if let Some(anchor) = self.anchors.get(&handle) {
            transform.offset[0] += anchor.shift[0];
            transform.offset[1] += anchor.shift[1];
        }
        transform
    }

    pub(in crate::windows) fn window_to_screen(
        &self,
        handle: u32,
        point: [f32; 2],
    ) -> Option<[f32; 2]> {
        let mut point = [point[0], point[1], 0.0];
        let mut current = Some(handle);
        while let Some(handle) = current {
            let window = self.windows.get(&handle)?;
            let [left, top, right, bottom] = window.transform_area()?;
            point[0] -= (right - left) * 0.5;
            point[1] -= (bottom - top) * 0.5;
            point = self.transform(handle, window).point(point);
            point[0] += (right + left) * 0.5;
            point[1] += (bottom + top) * 0.5;
            current = window.parent;
        }
        Some([point[0], point[1]])
    }

    pub(in crate::windows) fn screen_to_window(
        &self,
        handle: u32,
        point: [f32; 2],
    ) -> Option<(bool, [f32; 2])> {
        let mut path = Vec::new();
        let mut current = Some(handle);
        while let Some(handle) = current {
            let window = self.windows.get(&handle)?;
            path.push((handle, window));
            current = window.parent;
        }
        // Compose the inverse along the chain before applying the screen
        // point. Per-window subtractions would round it once per ancestor.
        let mut inverse = Transform::identity();
        for (handle, window) in path.into_iter().rev() {
            let [left, top, right, bottom] = window.transform_area()?;
            inverse.offset[0] -= (right + left) * 0.5;
            inverse.offset[1] -= (bottom + top) * 0.5;
            if window.procedures || self.anchors.contains_key(&handle) {
                inverse.append(self.transform(handle, window).inverse());
            }
            inverse.offset[0] += (right - left) * 0.5;
            inverse.offset[1] += (bottom - top) * 0.5;
        }
        let [a, b, depth] = inverse.rows;
        let mut mapped: Vector =
            std::array::from_fn(|i| point[0] * a[i] + point[1] * b[i] + inverse.offset[i]);
        // Intersect the screen ray with the local plane z = 0.
        if depth[2].abs() > f32::EPSILON {
            let dz = mapped[2] / depth[2];
            mapped[0] -= depth[0] * dz;
            mapped[1] -= depth[1] * dz;
        }
        Some((true, [mapped[0], mapped[1]]))
    }
}
