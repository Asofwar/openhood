use super::super::meta::tests::{effect_with, placement};
use super::*;
use oh_formats::swarm::ParticleDraw;

fn row() -> Ribbon {
    Ribbon {
        flags: CAMERA_STRIP,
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

#[test]
fn unknown_strip_controls_fail_before_drawing() {
    let mut row = row();
    row.flags |= 1 << 6;
    let effect = source(row).effect.clone();
    assert!(Trail::new(effect, 0, &placement()).is_err());
}
