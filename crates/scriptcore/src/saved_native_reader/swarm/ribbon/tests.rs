use super::super::meta::tests::{effect_with, placement};
use super::*;
use oh_formats::swarm::ParticleDraw;

fn row() -> Ribbon {
    Ribbon {
        flags: CAMERA_STRIP | FACE_EACH,
        lifetime: [2.; 2],
        offset: vec![0.],
        width: vec![2.],
        taper: 0.5,
        fade: 0.,
        alpha_decay: 0.,
        color: vec![[1.; 3]],
        alpha: vec![1.],
        length_color: vec![[1.; 3], [0.; 3]],
        length_alpha: vec![1., 0.],
        edge_color: vec![],
        edge_alpha: vec![],
        start_edge_alpha: vec![],
        end_edge_alpha: vec![],
        segment_count: 3,
        segment_length: 1.,
        draw: ParticleDraw {
            primary: 1,
            secondary: 2,
            format: 0,
            mode: 0,
            mode_word: None,
            mode_byte: None,
            flags: 0,
            buffer: 0,
            layer: 0,
            sort_offset: 0.,
        },
        tile_uv: -1,
        slip_curve_speed: 0.,
        slip_uv_speed: 0.,
        uv_repeat: 1.,
        directional_force: [0.; 3],
        wind: 0.,
        gravity: 0.,
        emit_color_map: u64::MAX,
        force_map: u64::MAX,
        map_repulse_strength: 0.,
    }
}

fn source(ribbon: Ribbon) -> Arc<LoadedParticleEffect> {
    let mut effect = effect_with(vec![], vec![]);
    effect.ribbons.push(ribbon);
    Arc::new(LoadedParticleEffect {
        effect: Arc::new(effect),
        textures: Default::default(),
    })
}

#[test]
fn explicit_world_points_replace_the_path_in_the_owner_frame() {
    let mut history = History::default();
    let mut owner = IDENTITY;
    owner[0][3] = -3.;
    let mut row = row();
    row.flags |= EXPLICIT_POINTS;
    history.replace(&row, &owner, &[3., 0., 0., 4., 2., 3.]);
    assert_eq!(history.head, [0.; 3]);
    assert_eq!(history.marks.len(), 2);
    assert_eq!(history.sample(1).center, [-1., 3., 2.]);
    assert!(history.full);
    history.replace(&row, &owner, &[]);
    assert!(history.marks.is_empty());
}

#[test]
fn a_jump_inserts_one_sample_and_the_tail_is_bounded() {
    let mut history = History::default();
    let mut row = row();
    row.alpha_decay = 0.25;
    let tick = |h: &mut History, x| h.update(&row, [x, 0., 0.], 1. / 30.);
    tick(&mut history, 1.);
    tick(&mut history, 1.25);
    assert_eq!(history.marks.len(), 2);
    assert_eq!(history.fraction, 0.25);
    assert_eq!(history.marks[0].alpha, 0.75);
    tick(&mut history, 7.);
    assert_eq!(history.marks.len(), 3);
    assert_eq!(history.marks[0].alpha, 1.);
    assert_eq!(history.length_factor(1), 1.);
    tick(&mut history, 8.);
    assert!(!history.full);
    tick(&mut history, 9.);
    assert!(history.full);
    assert_eq!(history.marks.len(), 4);
    assert_eq!(history.length_factor(1), 1. / 3.);
    tick(&mut history, 9.5);
    assert_eq!(history.sample(1).center[0], 8.5);
    assert_eq!(history.sample(3).center[0], 4.);
}

#[test]
fn the_owner_moves_the_whole_trail_and_adjacent_segments_share_an_edge() -> Result<()> {
    let source = source(row());
    let mut trail = Trail::new(source.effect.clone(), 0, &placement())?;
    let mut random = ParticleRandom::new(14);
    trail.start(&mut random);
    let view = View {
        eye: [0.; 3],
        forward: [0., 0., -1.],
    };
    let mut owner = IDENTITY;
    let mut local = IDENTITY;
    for x in [0., 1., 2.] {
        owner[0][3] = x * 8.;
        local[0][3] = x;
        trail.advance(0.5, owner, local, view, [1., 1., 0.25]);
    }
    let mut quads = Vec::new();
    trail.visit(&source, [1.; 4], &mut |_, d| quads.push(d.ribbon.unwrap()));
    assert_eq!(quads.len(), 2);
    assert_eq!(quads[0].corners[2..], quads[1].corners[..2]);
    assert_eq!(quads[0].corners[0], [18., -1., 0.]);
    assert_eq!(quads[1].corners[3], [16., 0.5, 0.]);
    assert_eq!(quads[0].colors[0][3], 0.25);
    assert_eq!(quads[1].colors[3][3], 0.);
    trail.advance(0.5, owner, local, view, [1.; 3]);
    assert!(trail.is_active());
    trail.advance(0.01, owner, local, view, [1.; 3]);
    assert!(!trail.is_active());
    trail.visit(&source, [1.; 4], &mut |_, _| panic!("expired ribbon"));
    Ok(())
}

#[test]
fn a_trail_stays_where_its_owner_went() -> Result<()> {
    use super::super::graph::{tests::TestHost, Graph};
    let mut effect = effect_with(vec![], vec![]);
    effect.ribbons.push(row());
    effect.commands.push(oh_formats::swarm::VisualCommand {
        placement: oh_formats::swarm::ComponentPlacement {
            lod: [1, 2],
            options: [1, 3],
            ..placement()
        },
        target: oh_formats::swarm::CommandTarget::Ribbon(0),
    });
    let mut host = TestHost::default();
    let mut graph = Graph::new(
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        }),
        &mut host,
    )?;
    let (mut rng, mut mixer) = (ParticleRandom::new(1), oh_audio::ObjectSounds::default());
    let view = View {
        eye: [0.; 3],
        forward: [0., 0., -1.],
    };
    graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
    for x in [0., 1., 2.] {
        let mut pose = IDENTITY;
        pose[0][3] = x;
        graph.advance(0.1, pose, view, &mut rng, &mut mixer, &mut host)?;
    }
    let mut ends = Vec::new();
    graph.visit([1.; 4], &mut |_, d| {
        ends.extend(d.ribbon.unwrap().corners.map(|c| c[0]));
    });
    let reach = |pick: fn(f32, f32) -> f32| ends.iter().copied().reduce(pick);
    assert_eq!([reach(f32::min), reach(f32::max)], [Some(0.), Some(2.)]);
    Ok(())
}

/// Corners of a strip along world X that then turns away from the camera.
fn turning(flags: u32) -> Result<Vec<RibbonQuad>> {
    turning_row(row(), flags)
}

fn turning_row(mut row: Ribbon, flags: u32) -> Result<Vec<RibbonQuad>> {
    row.flags = flags | EXPLICIT_POINTS;
    row.taper = 0.;
    row.length_alpha = vec![];
    row.start_edge_alpha = vec![0.5];
    row.end_edge_alpha = vec![0.];
    let source = source(row);
    let mut trail = Trail::new(source.effect.clone(), 0, &placement())?;
    trail.start(&mut ParticleRandom::new(14));
    // Swarm points (-x, z, y).
    trail.floats(14, &[0., 0., 0., -1., 0., 0., -1., 1., 0.]);
    let view = View {
        eye: [0.; 3],
        forward: [0., 0., -1.],
    };
    trail.advance(0.1, IDENTITY, IDENTITY, view, [1.; 3]);
    let mut quads = Vec::new();
    trail.visit(&source, [1.; 4], &mut |_, d| quads.extend(d.ribbon));
    Ok(quads)
}

#[test]
fn a_strip_that_faces_the_camera_once_carries_its_side_around_a_bend() -> Result<()> {
    let width = |quad: &RibbonQuad| dot(sub(quad.corners[2], quad.corners[3])).sqrt();
    let facing = turning(CAMERA_STRIP | FACE_EACH)?;
    assert_eq!([width(&facing[0]), width(&facing[1])], [0., 0.]);
    let carried = turning(CAMERA_STRIP)?;
    assert_eq!([width(&carried[0]), width(&carried[1])], [2., 2.]);
    Ok(())
}

/// The three choices of a strip that does not look at the camera.
#[test]
fn a_strip_without_a_camera_side_widens_along_one_axis() -> Result<()> {
    let reach = |flags| -> Result<[f32; 3]> {
        let [near, far, ..] = turning(flags)?[1].corners;
        Ok(sub(near, far))
    };
    // The texture starts above, and on the far side of the turned world X.
    assert_eq!(reach(0)?, [0., 2., 0.]);
    assert_eq!(reach(ALONG_X)?, [-2., 0., 0.]);
    assert_eq!(reach(ALONG_OWN_X)?, [-2., 0., 0.]);

    let mut turned = Trail::new(source(row()).effect.clone(), 0, &placement())?;
    turned.start(&mut ParticleRandom::new(14));
    let local = [[0., 0., 1., 0.], [0., 1., 0., 0.], [-1., 0., 0., 0.]];
    let view = View {
        eye: [0.; 3],
        forward: [0., 0., -1.],
    };
    turned.advance(0.1, IDENTITY, local, view, [1.; 3]);
    assert_eq!(turned.history.marks[0].side, [0., 0., 1.]);
    Ok(())
}

#[test]
fn a_strip_with_edges_of_their_own_is_drawn_in_two_halves() -> Result<()> {
    let mut row = row();
    row.length_color = vec![];
    row.color = vec![[1., 0., 0.]];
    row.edge_color = vec![[0., 1., 0.]];
    row.edge_alpha = vec![0.25];
    let quads = turning_row(row, CAMERA_STRIP | EDGE_COLOR | EDGE_ALPHA)?;
    assert_eq!(quads.len(), 4);
    let ([first, second], end) = ([&quads[0], &quads[1]], 0.5);
    assert_eq!(first.corners[1], second.corners[0]);
    let (edge, middle) = ([0., 1., 0., 0.25 * end], [1., 0., 0., end]);
    assert_eq!(first.colors[..2], [edge, middle]);
    assert_eq!(second.colors[..2], [middle, edge]);
    Ok(())
}

/// Hanging drool: the head stays, the laid points fall by the force and keep
/// one segment between them.
#[test]
fn a_flowing_strip_falls_and_keeps_its_segments() {
    let mut row = row();
    row.flags |= FLOWS;
    row.segment_length = 0.5;
    row.directional_force = [0., 0., -1.];
    let mut history = History::default();
    for x in [0., 1., 2.] {
        history.update(&row, [x, 0., 0.], 0.1);
    }
    assert_eq!(history.head, [2., 0., 0.]);
    let near = |a: [f32; 3], b: [f32; 3]| {
        assert!(dot(sub(a, b)).sqrt() < 1e-4, "{a:?} is not {b:?}");
    };
    let [a, b, c, tail] = [0, 1, 2, 3].map(|i| history.marks[i].center);
    near(a, [2., -0.1, 0.]);
    for (from, to) in [(a, b), (b, c)] {
        assert!((dot(sub(from, to)).sqrt() - 0.5).abs() < 1e-4);
        assert!(to[1] < 0. && to[0] < from[0]);
    }
    near(c, tail);
    assert!((history.fraction - 0.2).abs() < 1e-4);
}

#[test]
fn the_curves_over_the_length_slip_and_wrap() -> Result<()> {
    assert_eq!([slipped(0.5, 0.25), slipped(0.1, 0.35)], [0.25, 0.75]);
    let mut row = row();
    row.flags |= CURVE_SLIP | EXPLICIT_POINTS;
    row.slip_curve_speed = 1.5;
    let mut trail = Trail::new(source(row).effect.clone(), 0, &placement())?;
    trail.start(&mut ParticleRandom::new(14));
    trail.floats(14, &[0., 0., 0., -1., 0., 0.]);
    let view = View {
        eye: [0.; 3],
        forward: [0., 0., -1.],
    };
    for _ in 0..2 {
        trail.advance(0.01, IDENTITY, IDENTITY, view, [1.; 3]);
    }
    assert!((trail.curve_slip - 0.15).abs() < 1e-5);
    Ok(())
}

#[test]
fn the_edge_curves_fade_the_two_ends_of_a_strip() -> Result<()> {
    let quads = turning(CAMERA_STRIP)?;
    let alphas = [quads[0].colors, quads[1].colors].map(|c| [c[0][3], c[3][3]]);
    assert_eq!(alphas, [[0.5, 1.], [1., 0.]]);
    Ok(())
}

/// Length and width of a trail of two units in a nested visual whose size
/// grows threefold over the band the camera stands in the middle of.
fn zoomed_trail(flags: u32) -> Result<[f32; 2]> {
    use super::super::graph::{tests::TestHost, Graph};
    use oh_formats::swarm::{CommandTarget, VisualCommand, VisualNode};
    let place = |target| VisualCommand {
        placement: ComponentPlacement {
            lod: [1, 2],
            options: [1, 3],
            ..placement()
        },
        target,
    };
    let mut nested = place(CommandTarget::Visual(0));
    nested.placement.lod_scales = vec![[1., 1., 1.], [9., 3., 0.]];
    let mut effect = effect_with(vec![], vec![]);
    let mut row = row();
    row.flags |= flags;
    row.taper = 0.;
    row.length_alpha = vec![];
    effect.ribbons.push(row);
    effect.lod_distances = vec![0., 80.];
    effect.commands.push(nested);
    effect.subvisuals.push(VisualNode {
        flags: 0,
        seed: 0,
        lod_distances: vec![0., 80.],
        extended_lod_weights: [0.; 3],
        screen_size_range: [0.; 2],
        commands: vec![place(CommandTarget::Ribbon(0))],
    });
    let mut host = TestHost::default();
    let source = Arc::new(LoadedParticleEffect {
        effect: Arc::new(effect),
        textures: Default::default(),
    });
    let mut graph = Graph::new(source, &mut host)?;
    let (mut rng, mut mixer) = (ParticleRandom::new(1), oh_audio::ObjectSounds::default());
    graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
    for x in [0., 1., 2.] {
        let mut pose = IDENTITY;
        pose[0][3] = x;
        let view = View {
            eye: [x, 0., 40.],
            forward: [0., 0., -1.],
        };
        graph.advance(0.1, pose, view, &mut rng, &mut mixer, &mut host)?;
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    graph.visit([1.; 4], &mut |_, d| {
        let quad = d.ribbon.unwrap();
        assert_eq!(quad.colors[0][3], 1.);
        for corner in quad.corners {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(corner[axis]);
                hi[axis] = hi[axis].max(corner[axis]);
            }
        }
    });
    Ok([hi[0] - lo[0], hi[1] - lo[1]])
}

#[test]
fn a_nested_visual_zooms_with_the_size_of_its_band() -> Result<()> {
    assert_eq!(zoomed_trail(0)?, [4., 4.]);
    // A trail in the world is as wide as its row says.
    assert_eq!(zoomed_trail(IN_WORLD)?[1], 2.);
    Ok(())
}

#[test]
fn unknown_strip_controls_fail_before_drawing() {
    let mut row = row();
    row.flags |= 1 << 12;
    let effect = source(row).effect.clone();
    assert!(Trail::new(effect, 0, &placement()).is_err());
}
