use glam::{Mat4, Vec3};
use oh_render::preview::{camera_cascades, CameraView, CascadeSettings};

#[test]
fn cascades_cover_the_view_and_blend_before_each_split() -> anyhow::Result<()> {
    let view = CameraView::look_at([0., 4., 0.], [0., 4., -1.], 1.5, [1., 100.])?;
    let settings = CascadeSettings::default();
    let cascades = camera_cascades(&view, [1., 2., 1.], settings)?.unwrap();
    assert_eq!(cascades[2].far, settings.max_distance);
    assert!(cascades[0].far < cascades[1].far);
    for (index, cascade) in cascades.iter().enumerate() {
        let matrix = Mat4::from_cols_array_2d(&cascade.projection);
        assert!(cascade.texel_size > 0.);
        let mut depths = vec![cascade.near, cascade.far];
        if index > 0 {
            depths.push(cascades[index - 1].far);
            assert_eq!(cascade.near, cascades[index - 1].blend_start);
        }
        for depth in depths {
            let half_height = depth * 22.5f32.to_radians().tan();
            for side in [-1., 1.] {
                for height in [-1., 1.] {
                    let corner =
                        Vec3::new(side * half_height * 1.5, 4. + height * half_height, -depth);
                    let q = matrix.project_point3(corner);
                    assert!(q.x.abs() <= 1. && q.y.abs() <= 1. && (0. ..=1.).contains(&q.z));
                }
            }
        }
    }
    assert!(camera_cascades(&view, [0.; 3], settings).is_err());
    let beyond = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [70., 100.])?;
    assert!(camera_cascades(&beyond, [0., 1., 0.], settings)?.is_none());
    Ok(())
}

#[test]
fn sub_texel_camera_motion_keeps_projection_xy_stable_until_the_next_texel() -> anyhow::Result<()> {
    let settings = CascadeSettings::default();
    let view_at = |x| CameraView::look_at([x, 4., 0.], [x, 4., -1.], 1., [1., 100.]);
    let project = |x| {
        let view = view_at(x)?;
        Ok::<_, anyhow::Error>(camera_cascades(&view, [0., 1., 0.], settings)?.unwrap()[0])
    };
    let first = project(0.)?;
    let tiny = project(first.texel_size * 0.25)?;
    assert_eq!(first.projection, tiny.projection);
    let moved = project(first.texel_size * 0.75)?;
    let delta = Mat4::from_cols_array_2d(&moved.projection).project_point3(Vec3::ZERO)
        - Mat4::from_cols_array_2d(&first.projection).project_point3(Vec3::ZERO);
    assert!((delta.truncate().length() - 2. / settings.resolution as f32).abs() < 1e-6);
    Ok(())
}
