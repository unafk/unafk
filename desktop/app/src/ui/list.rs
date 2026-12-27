//! The list of computers, and the one that is chosen beside it. It follows
//! the Mac client's `ComputersView` (apple/Sources/unafk-mac/Views.swift).

use std::sync::Arc;

use eframe::egui::{self, Align, Align2, Color32, Frame, Layout, Margin, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use unafk_core::tailnet::Computer;

use super::model::{self, Model, PRESETS, State};
use super::theme::{self, ACCENT, FAINT, HERO, Icon, LINE, MUTED, OK, SURFACE, SURFACE2, TEXT, WARN};
use super::{Local, assistants};

pub fn show(ui: &mut Ui, model: &Arc<Model>, s: &State, local: &mut Local) {
    egui::Panel::top("title").exact_size(44.0).show_separator_line(false).frame(Frame::new()).show(ui, |ui| {
        let r = ui.max_rect();
        let galley = ui.painter().layout_job(theme::fact_job("unafk", MUTED, 11.0));
        ui.painter().galley(r.center() - galley.size() / 2.0, galley, MUTED);
        theme::line_bottom(ui, r);
    });
    egui::Panel::left("computers")
        .exact_size(400.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().inner_margin(Margin { left: 24, right: 24, top: 26, bottom: 18 }))
        .show(ui, |ui| column(ui, model, s, local));
    egui::CentralPanel::default().frame(Frame::new()).show(ui, |ui| {
        theme::line_left(ui, ui.max_rect());
        Frame::new().inner_margin(Margin::symmetric(32, 26)).show(ui, |ui| detail(ui, model, s, local));
    });
}

fn summary(s: &State) -> String {
    let ready = s.computers.iter().filter(|c| c.host == Some(true)).count();
    let off = s.computers.iter().filter(|c| model::is_computer(c) && !c.online).count();
    let mut text = format!("Tailnet · {ready} ready");
    if off > 0 {
        text += &format!(" · {off} offline");
    }
    text
}

fn column(ui: &mut Ui, model: &Arc<Model>, s: &State, local: &mut Local) {
    local.address_entered = false;
    // The foot first, so that the list takes what is left.
    egui::Panel::bottom("foot").show_separator_line(false).frame(Frame::new()).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if local.show_address {
            ui.horizontal(|ui| {
                let field = egui::TextEdit::singleline(&mut local.address).hint_text("Address or name").desired_width(ui.available_width() - 84.0).margin(vec2(10.0, 8.0));
                let entered = ui.add(field).lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if theme::outline_button(ui, "Open").clicked() || entered {
                    // Enter was for this field, not for the Connect button.
                    local.address_entered = entered;
                    model.connect(&local.address, 0);
                }
            });
        }
        if !s.note.is_empty() {
            theme::fact(ui, &s.note, WARN);
        }
        ui.horizontal(|ui| {
            assistants::list_button(ui, model, s);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::fact_button(ui, "Other address", FAINT).clicked() {
                    local.show_address = !local.show_address;
                }
            });
        });
        ui.horizontal(|ui| {
            let fine = s.tailscale_problem.is_none();
            theme::dot(ui, if fine { OK } else { WARN });
            theme::fact(ui, if fine { "Tailscale connected" } else { "Tailscale not connected" }, MUTED);
            if model.view_only {
                theme::fact(ui, "· View only", WARN);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| theme::fact(ui, concat!("v", env!("CARGO_PKG_VERSION")), FAINT));
        });
    });

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            theme::text(ui, "Your computers", 26.0, TEXT);
            theme::fact(ui, &summary(s), MUTED);
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if theme::icon_button(ui, Icon::Refresh, false, vec2(28.0, 28.0), "Look again").clicked() {
                model.refresh();
            }
        });
    });
    ui.add_space(10.0);

    let (main, others): (Vec<&Computer>, Vec<&Computer>) = s.computers.iter().partition(|c| model::openable(c));
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        if let Some(problem) = &s.tailscale_problem {
            notice(ui, "Tailscale", WARN, "Tailscale is not answering", problem);
        } else if s.listed && !s.computers.iter().any(|c| c.host != Some(false) && c.address != "127.0.0.1") {
            notice(ui, "List", MUTED, "No computer runs the host yet", "Install unafk host on the computer you want to reach. It takes a minute. How to: unafk.app");
        }
        for c in main {
            let selected = s.selected.as_deref() == Some(c.address.as_str());
            let row = computer_row(ui, c, selected);
            if row.double_clicked() && c.host == Some(true) {
                model.connect(&c.address, 0);
            } else if row.clicked() {
                model.select(&c.address);
            }
        }
        if !others.is_empty() {
            if others_row(ui, others.len(), local.show_others).clicked() {
                local.show_others = !local.show_others;
            }
            if local.show_others {
                ui.scope(|ui| {
                    ui.set_opacity(0.45);
                    for c in others {
                        computer_row(ui, c, false);
                    }
                });
            }
        }
    });
}

fn computer_row(ui: &mut Ui, c: &Computer, selected: bool) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
    let p = ui.painter();
    p.rect(r, 8.0, if selected { SURFACE2 } else { SURFACE }, Stroke::new(1.0, if selected { ACCENT } else { LINE }), StrokeKind::Inside);
    theme::paint_icon(p, Rect::from_center_size(pos2(r.left() + 26.0, r.center().y), vec2(18.0, 18.0)), theme::icon_for(&c.os), if selected { ACCENT } else { TEXT });
    theme::paint_text(p, pos2(r.left() + 52.0, r.top() + 22.0), Align2::LEFT_CENTER, &c.name, 15.0, TEXT);
    theme::paint_fact(p, pos2(r.left() + 52.0, r.top() + 42.0), &model::detail(c), MUTED);
    if model::openable(c) {
        theme::paint_icon(p, Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(11.0, 11.0)), Icon::ChevronRight, FAINT);
    }
    response
}

fn others_row(ui: &mut Ui, count: usize, open: bool) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
    let p = ui.painter();
    // A dashed line around it: these are not for opening.
    let inner = r.shrink(0.5);
    let corners = [inner.left_top(), inner.right_top(), inner.right_bottom(), inner.left_bottom(), inner.left_top()];
    p.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0, LINE), 4.0, 4.0));
    theme::paint_icon(p, Rect::from_center_size(pos2(r.left() + 26.0, r.center().y), vec2(17.0, 17.0)), Icon::Phone, MUTED);
    let title = if count == 1 { "1 other device".to_string() } else { format!("{count} other devices") };
    theme::paint_text(p, pos2(r.left() + 52.0, r.top() + 22.0), Align2::LEFT_CENTER, &title, 14.0, MUTED);
    theme::paint_fact(p, pos2(r.left() + 52.0, r.top() + 42.0), "Offline, or no host and no terminal", FAINT);
    theme::paint_icon(p, Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(11.0, 11.0)), if open { Icon::ChevronUp } else { Icon::ChevronDown }, FAINT);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn notice(ui: &mut Ui, tag: &str, color: Color32, title: &str, text: &str) {
    Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, LINE)).corner_radius(10.0).inner_margin(18).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        theme::fact(ui, tag, color);
        let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
        theme::paint_icon(ui.painter(), r, Icon::Warning, color);
        theme::text(ui, title, 17.0, TEXT);
        ui.add(egui::Label::new(egui::RichText::new(text).font(theme::body(13.0)).color(MUTED)).wrap().selectable(false));
    });
}

/// A boxed choice: what it is, what is chosen, and a menu to change it.
/// Returns the item picked this time.
fn choice(ui: &mut Ui, width: f32, label: &str, value: &str, items: &[(String, bool)]) -> Option<usize> {
    let (r, response) = ui.allocate_exact_size(vec2(width, 66.0), Sense::click());
    let p = ui.painter();
    p.rect(r, 8.0, if response.hovered() { SURFACE2 } else { SURFACE }, Stroke::new(1.0, LINE), StrokeKind::Inside);
    theme::paint_fact(p, pos2(r.left() + 14.0, r.top() + 20.0), label, MUTED);
    let clip = p.with_clip_rect(Rect::from_min_max(r.min, pos2(r.right() - 30.0, r.bottom())));
    theme::paint_text(&clip, pos2(r.left() + 14.0, r.top() + 44.0), Align2::LEFT_CENTER, value, 15.0, TEXT);
    theme::paint_icon(p, Rect::from_center_size(pos2(r.right() - 19.0, r.top() + 44.0), vec2(10.0, 10.0)), Icon::UpDown, MUTED);
    let mut picked = None;
    egui::Popup::menu(&response).show(|ui| {
        for (i, (title, on)) in items.iter().enumerate() {
            if ui.radio(*on, title).clicked() {
                picked = Some(i);
            }
        }
    });
    picked
}

fn detail(ui: &mut Ui, model: &Arc<Model>, s: &State, local: &Local) {
    let Some(c) = s.computers.iter().find(|c| Some(c.address.as_str()) == s.selected.as_deref()) else {
        let r = ui.max_rect();
        theme::paint_icon(ui.painter(), Rect::from_center_size(r.center() - vec2(0.0, 24.0), vec2(44.0, 44.0)), Icon::Computer, LINE);
        theme::paint_text(ui.painter(), r.center() + vec2(0.0, 24.0), Align2::CENTER_CENTER, "Pick a computer.", 15.0, MUTED);
        return;
    };
    let terminal_only = model::terminal_only(c);

    // The button row sits at the bottom whatever is above it.
    egui::Panel::bottom("go").show_separator_line(false).frame(Frame::new()).show(ui, |ui| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if !terminal_only {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !local.address_entered
                    && !ui.ctx().egui_wants_keyboard_input()
                    && !egui::Popup::is_any_open(ui.ctx());
                if theme::primary_button(ui, "Connect").clicked() || enter {
                    model.connect(&c.address, s.option_display);
                }
            }
            if c.host.is_none() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| theme::fact(ui, "Checking for the host…", MUTED));
            }
        });
    });

    // The picture of the computer gives way first when the window is low.
    let hero = (ui.available_height() - 230.0).clamp(80.0, 300.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), hero), Sense::hover());
    ui.painter().rect(r, 10.0, HERO, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let size = (hero * 0.42).min(84.0);
    theme::paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(size, size)), theme::icon_for(&c.os), LINE);
    ui.add_space(14.0);
    theme::text(ui, &c.name, 30.0, TEXT);
    theme::fact(ui, &model::detail(c), MUTED);
    ui.add_space(14.0);

    if terminal_only {
        let text = "unafk host is not installed on this computer, so its screen cannot be shown.";
        ui.add(egui::Label::new(egui::RichText::new(text).font(theme::body(13.0)).color(MUTED)).wrap().selectable(false));
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let width = ((ui.available_width() - 12.0) / 2.0).max(120.0);
        // Screens: the main one, then what the computer listed. Only worth a
        // menu when it has several.
        let mut screens = vec![("Main screen".to_string(), s.option_display == 0)];
        screens.extend(s.option_displays.iter().map(|d| (d.label(), s.option_display == d.id)));
        if let Some(i) = choice(ui, width, "Screen", &s.option_display_name(), &screens) {
            model.set_option_display(if i == 0 { 0 } else { s.option_displays[i - 1].id });
        }
        let presets: Vec<(String, bool)> = PRESETS.iter().enumerate().map(|(i, p)| (p.name.to_string(), i == s.preset)).collect();
        if let Some(i) = choice(ui, width, "Picture", PRESETS[s.preset].name, &presets) {
            model.set_preset(i);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::model::DEFAULT_PRESET;

    #[test]
    fn the_summary_line() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        let mut s = m.state();
        assert_eq!(summary(&s), "Tailnet · 0 ready");
        let c = |host, online| Computer { name: "studio".into(), address: "192.0.2.1".into(), os: "linux".into(), online, host, ssh: None };
        s.computers = vec![c(Some(true), true), c(Some(false), false), c(None, true)];
        assert_eq!(summary(&s), "Tailnet · 1 ready · 1 offline");
    }
}
