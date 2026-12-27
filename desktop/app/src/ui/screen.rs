//! A computer's screen: the bar on top, the picture, and what the mouse does
//! there. It follows the Mac client's `SessionView` and `VideoView`. Keys
//! are not handled here: they come from the window's own events (see
//! `mod.rs`), because egui does not say which key position was pressed.

use std::sync::Arc;

use eframe::egui::{self, Align, Color32, Frame, Layout, Margin, Rect, Response, Sense, Ui, UiBuilder, vec2};
use eframe::egui_wgpu;

use super::model::{Model, Phase, State};
use super::theme::{self, ACCENT, ERR, FAINT, Icon, MUTED, SURFACE, TEXT, WARN};
use super::video::{self, Paint};
use super::{Local, assistants};

/// How many of the host's scroll units one line, and one page, of a mouse
/// wheel is. A touchpad gives points, which go as they are.
const SCROLL_LINE: f32 = 40.0;
const SCROLL_PAGE: f32 = 400.0;

pub fn show(ui: &mut Ui, model: &Arc<Model>, s: &State, local: &mut Local) {
    egui::Panel::top("bar")
        .exact_size(44.0)
        .show_separator_line(false)
        .frame(Frame::new().fill(SURFACE).inner_margin(Margin { left: 14, right: 10, top: 0, bottom: 0 }))
        .show(ui, |ui| bar(ui, model, s));
    egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ui, |ui| {
        let area = ui.max_rect();
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        if s.phase == Phase::Live {
            if let Some((frame, serial)) = model.picture() {
                let place = video::letterbox(area, frame.w, frame.h);
                ui.painter().add(egui_wgpu::Callback::new_paint_callback(place, Paint { frame, serial }));
                pointer(ui, model, &response, place, local);
            }
        } else {
            local.buttons.clear();
            message(ui, area, model, s);
        }
    });
}

fn bar(ui: &mut Ui, model: &Arc<Model>, s: &State) {
    theme::line_bottom(ui, ui.max_rect().expand2(vec2(14.0, 0.0)));
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        theme::dot(ui, if s.phase == Phase::Live { ACCENT } else { FAINT });
        theme::text(ui, &s.session_name(), 14.0, TEXT);
        let screen = s.display_name();
        if !screen.is_empty() {
            theme::fact(ui, &screen, MUTED);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::soft_button(ui, "Disconnect").clicked() {
                model.disconnect();
            }
            let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            if theme::icon_button(ui, Icon::FullScreen, full, vec2(30.0, 28.0), "Full screen").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            if s.displays.len() > 1 {
                let button = theme::icon_button(ui, Icon::Screens, false, vec2(30.0, 28.0), "Screen");
                egui::Popup::menu(&button).show(|ui| {
                    for d in &s.displays {
                        if ui.radio(d.id == s.display, d.label()).clicked() {
                            model.connect(&s.session_host, d.id);
                        }
                    }
                });
            }
            let button = theme::icon_button(ui, Icon::Sparkles, s.access != unafk_core::assistant::Access::Off, vec2(30.0, 28.0), "Assistants");
            assistants::menu(&button, model, s);
            // Facts about the session, the least important first to go when
            // the window is narrow.
            if s.phase == Phase::Live && !s.facts.is_empty() {
                theme::fact(ui, &s.facts, theme::OK);
            }
            if model.view_only {
                theme::fact(ui, "View only", WARN);
            }
            if let Some(note) = assistants::bar_note(s) {
                theme::fact(ui, &note, WARN);
            }
            if s.phase == Phase::Live && !s.warning.is_empty() {
                theme::fact(ui, &s.warning, WARN);
            }
        });
    });
}

/// Where a point of the window is within the picture, 0–1. Outside the
/// picture the values go beyond that range, which hosts accept during a drag.
fn spot(place: Rect, p: egui::Pos2) -> (f64, f64) {
    (((p.x - place.left()) / place.width()) as f64, ((p.y - place.top()) / place.height()) as f64)
}

fn inside(x: f64, y: f64) -> bool {
    (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)
}

/// The host's scroll for one wheel event: positive `dy` scrolls up.
fn scroll_amount(unit: egui::MouseWheelUnit, delta: egui::Vec2) -> (f64, f64) {
    let k = match unit {
        egui::MouseWheelUnit::Point => 1.0,
        egui::MouseWheelUnit::Line => SCROLL_LINE,
        egui::MouseWheelUnit::Page => SCROLL_PAGE,
    };
    ((delta.x * k) as f64, (delta.y * k) as f64)
}

/// Turns this computer's mouse into input for the one in the picture.
fn pointer(ui: &Ui, model: &Model, response: &Response, place: Rect, local: &mut Local) {
    if place.width() <= 0.0 || place.height() <= 0.0 {
        return;
    }
    // False while a menu or another part of the window is under the pointer.
    let over = response.contains_pointer();
    let events = ui.input(|i| i.events.clone());
    for event in events {
        match event {
            egui::Event::PointerMoved(p) => {
                let (x, y) = spot(place, p);
                if !local.buttons.is_empty() || (over && inside(x, y)) {
                    model.pointer_move(x, y);
                }
            }
            egui::Event::PointerButton { pos, button, pressed, .. } => {
                let b = match button {
                    egui::PointerButton::Primary => 0,
                    egui::PointerButton::Secondary => 1,
                    egui::PointerButton::Middle => 2,
                    _ => continue,
                };
                let (x, y) = spot(place, pos);
                if pressed {
                    // A press on the black beside the picture is nobody's:
                    // the host would take it for a click on its screen's edge.
                    if !over || !inside(x, y) {
                        continue;
                    }
                    local.buttons.insert(b);
                } else if !local.buttons.remove(&b) {
                    // Pressed somewhere else in the window: not the host's.
                    continue;
                }
                model.pointer_button(b, pressed, x, y);
            }
            egui::Event::MouseWheel { unit, delta, .. } if over => {
                let (dx, dy) = scroll_amount(unit, delta);
                if dx != 0.0 || dy != 0.0 {
                    model.scroll(dx, dy);
                }
            }
            _ => {}
        }
    }
}

/// What is said over the picture while there is none.
fn message(ui: &mut Ui, area: Rect, model: &Model, s: &State) {
    ui.painter().rect_filled(area, 0.0, Color32::from_black_alpha(184));
    let width = (area.width() - 80.0).clamp(100.0, 560.0);
    let place = Rect::from_center_size(area.center(), vec2(width, 170.0));
    let mut ui = ui.new_child(UiBuilder::new().max_rect(place).layout(Layout::top_down(Align::Center)));
    ui.spacing_mut().item_spacing.y = 14.0;
    let centered = |ui: &mut Ui, text: &str, size: f32, color| {
        ui.add(egui::Label::new(egui::RichText::new(text).font(theme::body(size)).color(color)).wrap().halign(Align::Center).selectable(false));
    };
    match s.phase {
        Phase::Retrying => {
            theme::fact(&mut ui, "Session", WARN);
            centered(&mut ui, "Connection lost. Trying again…", 20.0, TEXT);
            centered(&mut ui, &format!("Attempt {} of 5.", s.attempt.max(1)), 14.0, MUTED);
            if theme::outline_button(&mut ui, "Stop trying").clicked() {
                model.disconnect();
            }
        }
        Phase::Connecting => {
            ui.add(egui::Spinner::new().size(18.0).color(MUTED));
            centered(&mut ui, &s.status, 15.0, MUTED);
            if theme::outline_button(&mut ui, "Cancel").clicked() {
                model.disconnect();
            }
        }
        _ => {
            theme::fact(&mut ui, "Session", ERR);
            centered(&mut ui, &s.status, 20.0, TEXT);
            if theme::outline_button(&mut ui, "Back to computers").clicked() {
                model.disconnect();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{MouseWheelUnit, pos2};

    #[test]
    fn positions_in_the_picture() {
        let place = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 450.0));
        assert_eq!(spot(place, pos2(100.0, 50.0)), (0.0, 0.0));
        assert_eq!(spot(place, pos2(500.0, 275.0)), (0.5, 0.5));
        assert_eq!(spot(place, pos2(900.0, 500.0)), (1.0, 1.0));
        let (x, y) = spot(place, pos2(20.0, 600.0));
        assert!(x < 0.0 && y > 1.0, "a drag may leave the picture");
    }

    #[test]
    fn wheel_to_scroll() {
        assert_eq!(scroll_amount(MouseWheelUnit::Point, vec2(3.0, -7.0)), (3.0, -7.0));
        assert_eq!(scroll_amount(MouseWheelUnit::Line, vec2(0.0, 1.0)), (0.0, 40.0));
        assert_eq!(scroll_amount(MouseWheelUnit::Page, vec2(0.0, -1.0)), (0.0, -400.0));
    }
}
