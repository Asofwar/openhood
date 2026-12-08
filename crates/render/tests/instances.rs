use oh_render::preview::{CameraView, Instance};

#[test]
fn instance_transform_preserves_pivot_and_positive_y_rotation() {
    let instance = Instance::new([4., 2., 7.], 2., std::f32::consts::FRAC_PI_2);
    assert_eq!(instance.transform_point([0.; 3]), [4., 2., 7.]);
    let point = instance.transform_point([1., 1., 0.]);
    for (actual, expected) in point.into_iter().zip([4., 4., 5.]) {
        assert!((actual - expected).abs() < 1e-5);
    }
}

#[test]
fn culling_keeps_bounds_intersecting_the_view_and_rejects_hidden_spheres() -> anyhow::Result<()> {
    let view = CameraView::look_at([0., 0., 0.], [0., 0., -1.], 1., [1., 10.])?;
    assert!(view.sphere_visible([0., 0., -4.], 0.5));
    assert!(view.sphere_visible([0., 0., -0.6], 0.5));
    assert!(view.sphere_visible([1.8, 0., -4.], 0.3));
    assert!(!view.sphere_visible([2.5, 0., -4.], 0.3));
    assert!(!view.sphere_visible([0., 0., 2.], 0.5));
    assert!(!view.sphere_visible([0., 0., -12.], 0.5));
    assert!(CameraView::look_at([0.; 3], [0.; 3], 1., [1., 10.]).is_err());
    Ok(())
}
