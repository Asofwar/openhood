//! Rigid transforms used by the spatial index at group insertion.
//! Keep the per-slot conversion separate from the affine frame used for
//! geometry. Rounding after composition can change a sphere boundary test.

use super::{Affine, NativeTransform};

/// Rotate a vector by the saved quaternion, with the scalar component last.
pub fn rotate_vector(rotation: [f32; 4], vector: [f32; 3]) -> [f32; 3] {
    let axis = [rotation[0], rotation[1], rotation[2]];
    let first = cross(axis, vector);
    let twisted = std::array::from_fn(|i| first[i] + rotation[3] * vector[i]);
    let second = cross(axis, twisted);
    std::array::from_fn(|i| second[i] * 2.0 + vector[i])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Rotation derived from a slot's three basis columns. The native
/// conversion does not renormalize the result.
pub fn slot_rotation(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> [f32; 4] {
    let diag = [x[0], y[1], z[2]];
    let trace = diag[0] + diag[1] + diag[2];
    let differences = [y[2] - z[1], z[0] - x[2], x[1] - y[0]];
    if trace > 0.0 {
        let root = (1.0 + trace).sqrt();
        let [x, y, z] = differences.map(|v| v * (0.5 / root));
        return [x, y, z, root * 0.5];
    }
    // Equal diagonal entries prefer the later axis.
    let i = if diag[0] > diag[1] && diag[0] > diag[2] {
        0
    } else if diag[1] > diag[2] {
        1
    } else {
        2
    };
    let j = (i + 1) % 3;
    let k = (i + 2) % 3;
    let root = (1.0 + (diag[i] - (diag[j] + diag[k]))).sqrt();
    let scale = 0.5 / root;
    let axes = [x, y, z];
    let mut q = [0.0; 4];
    q[i] = root * 0.5;
    q[j] = (axes[i][j] + axes[j][i]) * scale;
    q[k] = (axes[i][k] + axes[k][i]) * scale;
    q[3] = differences[i] * scale;
    q
}

impl NativeTransform {
    pub(super) fn from_slot(matrix: &Affine) -> Self {
        let column = |n: usize| matrix.map(|row| row[n]);
        Self {
            position: column(3),
            rotation: slot_rotation(column(0), column(1), column(2)),
            parent: None,
        }
    }

    /// Express a child transform in this frame. The result is detached,
    /// with no scale or quaternion normalization applied.
    pub fn compose_child(self, child: Self) -> Self {
        let [ax, ay, az, aw] = self.rotation;
        let [bx, by, bz, bw] = child.rotation;
        let a = [ax, ay, az];
        let b = [bx, by, bz];
        let product = cross(a, b);
        let [x, y, z] = std::array::from_fn(|i| (product[i] + aw * b[i]) + a[i] * bw);
        let dot = (az * bz + ay * by) + ax * bx;
        let offset = rotate_vector(self.rotation, child.position);
        Self {
            position: std::array::from_fn(|i| offset[i] + self.position[i]),
            rotation: [x, y, z, aw * bw - dot],
            parent: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_on_the_three_half_turns_keep_the_dominant_axis() {
        for i in 0..3 {
            let mut basis = [[0.; 3]; 3];
            for (axis, column) in basis.iter_mut().enumerate() {
                column[axis] = if axis == i { 1. } else { -1. };
            }
            let mut expected = [0.; 4];
            expected[i] = 1.;
            assert_eq!(slot_rotation(basis[0], basis[1], basis[2]), expected);
        }
    }

    #[test]
    fn slot_rounding_survives_the_parent_and_child_rotations() {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let root = NativeTransform {
            position: [10., 0., 11.],
            rotation: [0., q, 0., q],
            parent: None,
        };
        let slot =
            NativeTransform::from_slot(&[[0., 0., 1., 0.], [0., 1., 0., 2.], [-1., 0., 0., 1.]]);
        let pose = root.compose_child(slot);
        assert_eq!(pose.position, [11., 2., 11.]);
        assert_eq!(pose.rotation, [0., 2. * (q * q), 0., 0.]);
        assert!(pose.rotation[1] < 1.);
    }
}
