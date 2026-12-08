use oh_dbpf::PackageWriter;
use oh_formats::motive_tuning::KEY;
use oh_sim::{
    household::Household,
    locomotion::Walker,
    needs::{Decision, NeedEventKind},
};
use oh_tools::lot_data::{
    demo::{self, actions},
    household_demo::{HouseholdSession, TuningStatus},
};
use oh_vfs::{GameInstall, Vfs};

#[test]
fn package_parameters_change_the_action_chosen_at_startup() -> anyhow::Result<()> {
    let (_folder, vfs) = tuning_fixture(
        br#"<Motives><Motive>
        <Tuning kind="Energy" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="60" initialMax="80"/>
        <Tuning kind="Fun" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="-80" initialMax="-70"/>
        </Motive></Motives>"#,
    )?;
    let first_choice = |session: &mut HouseholdSession| -> anyhow::Result<_> {
        session.tick()?;
        Ok(session
            .household
            .scene_mut()
            .take_need_events()
            .into_iter()
            .find_map(|event| match event.kind {
                NeedEventKind::Decision(Decision::Selected(choice))
                    if event.actor == actions::ACTOR =>
                {
                    Some(choice.action)
                }
                _ => None,
            }))
    };
    let mut authored = HouseholdSession::new(None)?;
    let mut tuned = HouseholdSession::new(Some(&vfs))?;
    assert_eq!(authored.tuning.status, TuningStatus::Authored);
    assert_eq!(tuned.tuning.status, TuningStatus::Loaded);
    assert_eq!(tuned.tuning.fields_applied, 4);
    assert_eq!(first_choice(&mut authored)?, Some(actions::REST.0));
    assert_eq!(first_choice(&mut tuned)?, Some(actions::WATER.0));
    Ok(())
}

#[test]
fn unavailable_tuning_keeps_defaults_per_need() -> anyhow::Result<()> {
    let missing = Vfs::new(Vec::new())?;
    let authored = HouseholdSession::new(Some(&missing))?;
    assert_eq!(authored.tuning.status, TuningStatus::Missing);
    assert_eq!(authored.tuning.fields_applied, 0);
    let (_folder, malformed) = tuning_fixture(b"<Motives>")?;
    assert_eq!(
        HouseholdSession::new(Some(&malformed))?.tuning.status,
        TuningStatus::Invalid
    );
    let (_folder, partial) = tuning_fixture(
        br#"<Motives><Motive>
        <Tuning kind="Energy" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="20" initialMax="-30"/>
        <Tuning kind="Fun" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="0" initialMax="20"/>
        </Motive></Motives>"#,
    )?;
    let partial = HouseholdSession::new(Some(&partial))?;
    let needs = partial
        .household
        .scene()
        .need_values(actions::ACTOR)
        .unwrap();
    assert_eq!(partial.tuning.fields_applied, 2);
    assert_eq!(needs.energy_milli, 28_000);
    assert_eq!(needs.engagement_milli, 55_000);
    Ok(())
}

fn tuning_fixture(xml: &[u8]) -> anyhow::Result<(tempfile::TempDir, Vfs)> {
    let folder = tempfile::tempdir()?;
    let packages = folder.path().join("GameData/Shared/Packages");
    std::fs::create_dir_all(&packages)?;
    let mut writer = PackageWriter::new();
    writer.add(KEY, xml, true)?;
    std::fs::write(packages.join("FullBuild0.package"), writer.finish()?)?;
    let vfs = Vfs::new(GameInstall::discover(folder.path())?.sources().to_vec())?;
    Ok((folder, vfs))
}

#[test]
fn both_members_satisfy_needs_over_two_game_days() -> anyhow::Result<()> {
    let mut session = HouseholdSession::new(None)?;
    let summary = session.run_days(2)?;
    assert_eq!(summary.len(), 2);
    for day in &summary {
        assert!(day
            .members
            .iter()
            .all(|member| member.rests > 0 && member.waters > 0));
        assert!(day
            .members
            .iter()
            .all(|member| member.returns + member.missed == 1));
    }
    assert_eq!(summary[0].members[1].missed, 1);
    assert!(summary[1].members.iter().all(|member| member.returns == 1));
    Ok(())
}

#[test]
fn selected_members_keep_independent_queues_and_share_a_reservation() -> anyhow::Result<()> {
    let courtyard = demo::courtyard();
    let nav = demo::courtyard_navigation(&courtyard)?;
    let mut scene = actions::scene(&courtyard, &nav)?;
    let first = actions::ACTOR;
    let second = first + 1;
    scene.add_actor(
        second,
        Walker::courtyard(&nav, demo::NAVIGATION_ROUTE[0])?,
        30,
    )?;
    scene.configure_needs(first, actions::needs_profile()?, false)?;
    scene.configure_needs(second, actions::needs_profile()?, true)?;
    let mut family = Household::new(5, [second, first], first, scene)?;
    assert_eq!(family.id(), 5);
    assert_eq!(family.members().collect::<Vec<_>>(), [first, second]);
    assert!(family.select(99).is_err());
    assert_eq!(family.selected(), first);
    let first_request = family.enqueue_selected(actions::REST.0, actions::REST.1)?;
    family.select(second)?;
    family.set_selected_autonomy(false)?;
    let second_request = family.enqueue_selected(actions::REST.0, actions::REST.1)?;
    assert_ne!(first_request, second_request);
    assert_eq!(family.scene().queued(first), 1);
    assert_eq!(family.scene().queued(second), 1);
    family.scene_mut().tick(&nav, oh_script::evaluate)?;
    assert_eq!(family.scene().reserved_by(actions::REST.1), Some(first));
    family.stop_selected();
    family.scene_mut().tick(&nav, oh_script::evaluate)?;
    assert_eq!(family.scene().reserved_by(actions::REST.1), Some(first));
    family.select(first)?;
    family.stop_selected();
    family.scene_mut().tick(&nav, oh_script::evaluate)?;
    assert_eq!(family.scene().reserved_by(actions::REST.1), None);
    Ok(())
}
