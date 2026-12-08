use eframe::egui::{self, Align, Color32, FontId, Frame, Layout, Margin, RichText, Stroke};
use oh_sim::{
    attendance::{AttendanceEvent, AttendanceKind, Presence},
    clock::{GameSpeed, MINUTES_PER_DAY},
    interactions::{AttendanceRecord, Phase, RequestAction},
    social::{SocialAction, SocialEvent, SocialOutcome},
};
use oh_ui::lot_data::{demo::actions, structures::BuildingView};

use super::{Command, GameApp};

const INK: Color32 = Color32::from_rgb(236, 238, 230);
const MUTED: Color32 = Color32::from_rgb(168, 187, 177);
const PANEL: Color32 = Color32::from_rgb(25, 37, 35);
const FIELD: Color32 = Color32::from_rgb(35, 51, 47);
const LINE: Color32 = Color32::from_rgb(61, 81, 73);
const ACCENT: Color32 = Color32::from_rgb(241, 190, 123);
const ALERT: Color32 = Color32::from_rgb(255, 169, 142);

pub(crate) fn style(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(14, 25, 23);
    visuals.override_text_color = Some(INK);
    visuals.selection.bg_fill = Color32::from_rgb(76, 63, 42);
    visuals.selection.stroke = Stroke::new(1., ACCENT);
    visuals.widgets.inactive.bg_fill = FIELD;
    visuals.widgets.inactive.weak_bg_fill = FIELD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1., LINE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(52, 71, 63);
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1., MUTED);
    visuals.widgets.active.bg_fill = Color32::from_rgb(77, 64, 42);
    visuals.widgets.active.weak_bg_fill = visuals.widgets.active.bg_fill;
    visuals.widgets.active.bg_stroke = Stroke::new(1., ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., LINE);
    context.set_visuals(visuals);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(7., 6.);
        style.spacing.interact_size.y = 26.;
        style.spacing.button_padding = egui::vec2(9., 4.);
    });
}

pub(super) fn show(app: &mut GameApp, ui: &mut egui::Ui) {
    let mut command = None;
    egui::Panel::top("game-header")
        .resizable(false)
        .frame(panel(16, 9))
        .show(ui, |ui| {
            toolbar(app, ui, &mut command);
        });
    if app.show_slot {
        egui::Panel::top("game-slot")
            .resizable(false)
            .frame(panel(16, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Save file");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.slot)
                            .desired_width(440.)
                            .hint_text("courtyard.ohs"),
                    );
                    action(ui, &mut command, "New game", true, Command::New);
                });
            });
    }
    egui::Panel::left("household-inspector")
        .resizable(false)
        .default_size(276.)
        .frame(panel(16, 12))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| sidebar(app, ui, &mut command));
        });
    egui::Panel::bottom("game-status")
        .resizable(false)
        .frame(panel(16, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some((message, error)) = &app.feedback {
                    ui.label(RichText::new(message).color(if *error { ALERT } else { INK }));
                } else {
                    ui.label(
                        RichText::new("Drag to look · Scroll to zoom · WASD move · Q/E height")
                            .color(MUTED),
                    );
                }
            });
        });
    egui::CentralPanel::default()
        .frame(Frame::new().fill(PANEL))
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin::symmetric(12, 5))
                .show(ui, |ui| {
                    scene_controls(app, ui, &mut command);
                });
            app.draw(ui);
        });
    if let Some(command) = command {
        app.feedback = match app.command(command) {
            Ok(message) => message.map(|message| (message.to_owned(), false)),
            Err(error) => Some((format!("{error:#}"), true)),
        };
        ui.ctx().request_repaint();
    }
}

fn panel(horizontal: i8, vertical: i8) -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1., LINE))
        .inner_margin(Margin::symmetric(horizontal, vertical))
}

fn toolbar(app: &mut GameApp, ui: &mut egui::Ui, command: &mut Option<Command>) {
    let (minute, speed) = app
        .session
        .household
        .scene()
        .calendar()
        .map_or((0, GameSpeed::Paused), |clock| {
            (clock.minute(), clock.speed())
        });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Courtyard Studio").size(22.).strong());
        ui.add_space(13.);
        ui.separator();
        ui.add_space(8.);
        ui.label(RichText::new(calendar_time(minute)).size(16.).strong());
        ui.add_space(8.);
        for (value, label) in [
            (GameSpeed::Paused, "Pause"),
            (GameSpeed::Normal, "1×"),
            (GameSpeed::Fast, "4×"),
        ] {
            if ui.selectable_label(speed == value, label).clicked() {
                *command = Some(Command::Speed(value));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.selectable_label(app.show_slot, "Slot").clicked() {
                app.show_slot = !app.show_slot;
            }
            action(
                ui,
                command,
                "Load",
                !app.slot.trim().is_empty(),
                Command::Load,
            );
            action(
                ui,
                command,
                "Save",
                !app.slot.trim().is_empty(),
                Command::Save,
            );
        });
    });
}

fn scene_controls(app: &mut GameApp, ui: &mut egui::Ui, command: &mut Option<Command>) {
    ui.horizontal(|ui| {
        for (view, label) in [
            (BuildingView::Cutaway(1), "Floor 1"),
            (BuildingView::Cutaway(2), "Floor 2"),
            (BuildingView::Exterior, "Exterior"),
        ] {
            if ui.selectable_label(app.view == view, label).clicked() {
                app.view = view;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            action(ui, command, "Reset view", true, Command::ResetCamera);
            let active = app.session.household.selected();
            let present = app.session.household.scene().walker(active).is_some();
            action(ui, command, "Find member", present, Command::Focus);
        });
    });
}

fn sidebar(app: &GameApp, ui: &mut egui::Ui, command: &mut Option<Command>) {
    let household = &app.session.household;
    let scene = household.scene();
    let active = household.selected();
    let peer = household.members().find(|&id| id != active);
    let at_home = scene.walker(active).is_some();
    ui.label(RichText::new("Household").size(20.).strong());
    for id in household.members() {
        let label = scene.attendance(id).map_or("At home", |status| {
            presence_label(status.kind, status.presence)
        });
        if portrait_row(ui, id, label, id == active).clicked() {
            *command = Some(Command::Select(id));
        }
    }
    section(ui, "Needs");
    if let Some(values) = scene.need_values(active) {
        meter(
            ui,
            "Energy",
            values.energy_milli as f32 / 100_000.,
            Color32::from_rgb(228, 173, 106),
        );
        meter(
            ui,
            "Engagement",
            values.engagement_milli as f32 / 100_000.,
            Color32::from_rgb(126, 181, 155),
        );
    }
    if let Some(mut autonomous) = scene.autonomy(active) {
        if ui.checkbox(&mut autonomous, "Act autonomously").changed() {
            *command = Some(Command::Autonomy(autonomous));
        }
    }
    section(ui, "Actions");
    ui.horizontal(|ui| {
        action(ui, command, "Rest on bench", at_home, Command::Rest);
        action(ui, command, "Water plants", at_home, Command::Water);
    });
    if let Some(peer) = peer {
        let available = at_home && scene.walker(peer).is_some();
        ui.horizontal(|ui| {
            action(
                ui,
                command,
                "Greet",
                available,
                Command::Social(peer, SocialAction::Greet),
            );
            action(
                ui,
                command,
                "Disagree",
                available,
                Command::Social(peer, SocialAction::Disagree),
            );
        });
    }
    section(ui, "Queue");
    if scene.requests(active).next().is_none() {
        ui.label(RichText::new("No pending actions").color(MUTED));
    } else {
        egui::ScrollArea::vertical()
            .id_salt("queue")
            .max_height(84.)
            .show(ui, |ui| {
                for entry in scene.requests(active) {
                    ui.push_id(entry.ticket, |ui| {
                        ui.horizontal(|ui| {
                            let label = match entry.action {
                                RequestAction::Object(action) if action == actions::REST.0 => {
                                    "Rest"
                                }
                                RequestAction::Object(action) if action == actions::WATER.0 => {
                                    "Water plants"
                                }
                                RequestAction::Object(_) => "Interaction",
                                RequestAction::Social(SocialAction::Greet) => "Greet",
                                RequestAction::Social(SocialAction::Disagree) => "Disagree",
                            };
                            let phase = if entry.cancelled {
                                "Cancelling"
                            } else {
                                match entry.phase {
                                    Some(Phase::Approaching) => "Approaching",
                                    Some(Phase::Executing) => "In progress",
                                    None => "Waiting",
                                }
                            };
                            ui.label(label);
                            ui.label(RichText::new(phase).small().color(MUTED));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                action(
                                    ui,
                                    command,
                                    "Cancel",
                                    !entry.cancelled,
                                    Command::Cancel(entry.ticket),
                                );
                            });
                        });
                    });
                }
            });
        action(ui, command, "Clear queue", true, Command::Stop);
    }
    section(ui, "Schedule");
    if let Some(status) = scene.attendance(active) {
        let title = if status.kind == AttendanceKind::Work {
            "Work"
        } else {
            "School"
        };
        ui.label(format!("{title} · {} credit", status.summary.credit));
        if let Some(next) = status.next_minute {
            let next_label = match status.presence {
                Presence::Away => "Returns",
                Presence::Waiting => "Departure deadline",
                Presence::Home => "Next attendance",
            };
            ui.label(RichText::new(format!("{next_label} · {}", calendar_time(next))).color(MUTED));
        }
    }
    if let Some(peer) = peer {
        section(ui, "Relationship");
        ui.label(format!(
            "{} · {:+}",
            member_name(peer),
            scene.relationship(active, peer).unwrap_or_default()
        ));
    }
    if let Some(skill) = scene.gardening(active) {
        section(ui, "Skills");
        ui.label(format!("Gardening · Level {}", skill.level));
        ui.label(RichText::new(format!("{} / 60 practice points", skill.points)).color(MUTED));
    }
}

fn section(ui: &mut egui::Ui, label: &str) {
    ui.add_space(6.);
    ui.separator();
    ui.label(RichText::new(label).strong());
}

fn meter(ui: &mut egui::Ui, label: &str, value: f32, tint: Color32) {
    ui.horizontal(|ui| {
        ui.add_sized([84., 16.], egui::Label::new(label).halign(Align::Min));
        ui.add(
            egui::ProgressBar::new(value)
                .desired_width(111.)
                .desired_height(14.)
                .fill(tint),
        );
        ui.label(format!("{:.0}", value * 100.));
    });
}

fn action(
    ui: &mut egui::Ui,
    out: &mut Option<Command>,
    label: &str,
    enabled: bool,
    command: Command,
) {
    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
        *out = Some(command);
    }
}

fn portrait_row(ui: &mut egui::Ui, id: u32, status: &str, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 48.), egui::Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, member_name(id)));
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        5.,
        if selected {
            Color32::from_rgb(65, 57, 42)
        } else {
            FIELD
        },
    );
    if selected || response.hovered() || response.has_focus() {
        painter.rect_stroke(
            rect,
            5.,
            Stroke::new(
                1.,
                if selected || response.has_focus() {
                    ACCENT
                } else {
                    MUTED
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    let avatar = egui::Rect::from_min_size(rect.min + egui::vec2(7., 5.), egui::vec2(38., 38.));
    let brush = painter.with_clip_rect(avatar);
    let shirt = if id == actions::ACTOR {
        Color32::from_rgb(58, 138, 168)
    } else {
        Color32::from_rgb(184, 112, 60)
    };
    brush.rect_filled(avatar, 5., Color32::from_rgb(18, 31, 29));
    let center = avatar.center();
    brush.rect_filled(
        egui::Rect::from_center_size(center + egui::vec2(0., 15.), egui::vec2(30., 19.)),
        8.,
        shirt,
    );
    brush.circle_filled(
        center - egui::vec2(0., 3.),
        10.,
        Color32::from_rgb(203, 145, 111),
    );
    brush.rect_filled(
        egui::Rect::from_center_size(center - egui::vec2(0., 10.), egui::vec2(21., 9.)),
        4.,
        Color32::from_rgb(42, 42, 55),
    );
    for x in [-3.5, 3.5] {
        brush.circle_filled(
            center + egui::vec2(x, -3.),
            1.2,
            Color32::from_rgb(53, 37, 35),
        );
    }
    let text = rect.min + egui::vec2(54., 7.);
    painter.text(
        text,
        egui::Align2::LEFT_TOP,
        member_name(id),
        FontId::proportional(16.),
        if selected { ACCENT } else { INK },
    );
    painter.text(
        text + egui::vec2(0., 20.),
        egui::Align2::LEFT_TOP,
        status,
        FontId::proportional(12.),
        MUTED,
    );
    response
}

fn member_name(id: u32) -> &'static str {
    if id == actions::ACTOR {
        "Mira"
    } else {
        "Rowan"
    }
}

fn calendar_time(minute: u64) -> String {
    let day = (minute / MINUTES_PER_DAY % 7) as usize;
    let time = minute % MINUTES_PER_DAY;
    let weekday = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][day];
    format!("{weekday} {:02}:{:02}", time / 60, time % 60)
}

fn presence_label(kind: AttendanceKind, presence: Presence) -> &'static str {
    match (kind, presence) {
        (_, Presence::Home) => "At home",
        (AttendanceKind::Work, Presence::Waiting) => "Waiting to leave for work",
        (AttendanceKind::School, Presence::Waiting) => "Waiting to leave for school",
        (AttendanceKind::Work, Presence::Away) => "At work",
        (AttendanceKind::School, Presence::Away) => "At school",
    }
}

pub(super) fn social_feedback(event: SocialEvent) -> String {
    let outcome = match event.outcome {
        SocialOutcome::Completed => {
            return format!(
                "{} and {} · relationship {:+}",
                member_name(event.actor),
                member_name(event.peer),
                event.value
            )
        }
        SocialOutcome::Cancelled => "conversation cancelled",
        SocialOutcome::Unavailable => "the other member is away",
        SocialOutcome::Busy => "the other member is busy",
        SocialOutcome::Unreachable => "no route to the other member",
    };
    format!("{} · {outcome}", member_name(event.actor))
}

pub(super) fn attendance_feedback(record: AttendanceRecord) -> String {
    let activity = if record.actor == actions::ACTOR {
        "work"
    } else {
        "school"
    };
    let result = match record.event {
        AttendanceEvent::Departed { late: false } => format!("left for {activity}"),
        AttendanceEvent::Departed { late: true } => format!("left late for {activity}"),
        AttendanceEvent::Missed => format!("missed {activity}"),
        AttendanceEvent::Returned { credit } => {
            format!("returned from {activity} · +{credit} credit")
        }
    };
    format!("{} {result}", member_name(record.actor))
}
