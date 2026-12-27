//! The colours of the unafk apps and website, and the few controls the
//! window is made of. They follow the Mac client (`Ink`, `Fact`, `Outline`,
//! `Primary`, `BarButton` in apple/Sources/unafk-mac/Views.swift).
//!
//! The Mac client draws its symbols from Apple's own symbol font, which
//! cannot be shipped; the ones here are drawn as lines.

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, text::LayoutJob,
    text::TextFormat, vec2,
};

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const BG: Color32 = hex(0x0E0F11);
pub const SURFACE: Color32 = hex(0x17191C);
pub const SURFACE2: Color32 = hex(0x212429);
pub const LINE: Color32 = hex(0x2C3036);
pub const TEXT: Color32 = hex(0xF3F4F6);
pub const MUTED: Color32 = hex(0x9AA1AB);
pub const FAINT: Color32 = hex(0x5E5E5B);
pub const ACCENT: Color32 = hex(0xFF5A36);
pub const ACCENT_SOFT: Color32 = hex(0x3A1E17);
pub const OK: Color32 = hex(0x4ADE80);
pub const WARN: Color32 = hex(0xFFC81F);
pub const ERR: Color32 = hex(0xFF4B3E);
/// Text on the accent colour.
pub const INK: Color32 = hex(0x161616);
/// The picture of a computer in the detail pane sits on this.
pub const HERO: Color32 = hex(0x15181D);

/// Makes egui's own controls (menus, the text field, scroll bars) fit in.
pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.extreme_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.inactive.bg_fill = SURFACE2;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.hovered.bg_fill = SURFACE2;
    v.widgets.hovered.weak_bg_fill = SURFACE2;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.active.bg_fill = SURFACE2;
    v.widgets.active.weak_bg_fill = SURFACE2;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.open.weak_bg_fill = SURFACE2;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.interaction.selectable_labels = false;
    });
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Small capital letters in the fixed-width face, for facts about a thing.
pub fn fact_job(text: &str, color: Color32, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(&text.to_uppercase(), 0.0, TextFormat { font_id: FontId::monospace(size), color, extra_letter_spacing: 1.1, ..Default::default() });
    job
}

pub fn fact(ui: &mut Ui, text: &str, color: Color32) -> Response {
    ui.add(egui::Label::new(fact_job(text, color, 10.0)).selectable(false))
}

/// A fact that can be clicked.
pub fn fact_button(ui: &mut Ui, text: &str, color: Color32) -> Response {
    ui.add(egui::Label::new(fact_job(text, color, 10.0)).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand)
}

/// A line of ordinary text.
pub fn text(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(body(size)).color(color)).selectable(false))
}

fn sized_button(ui: &mut Ui, label: &str, size: f32, color: Color32, padding: Vec2) -> (Rect, Response, std::sync::Arc<egui::Galley>) {
    let galley = ui.painter().layout_no_wrap(label.to_string(), body(size), color);
    let (rect, response) = ui.allocate_exact_size(galley.size() + padding * 2.0, Sense::click());
    (rect, response.on_hover_cursor(CursorIcon::PointingHand), galley)
}

/// A quiet button with a line around it.
pub fn outline_button(ui: &mut Ui, label: &str) -> Response {
    let (rect, response, galley) = sized_button(ui, label, 14.0, TEXT, vec2(16.0, 9.0));
    let fill = if response.is_pointer_button_down_on() || response.hovered() { SURFACE2 } else { Color32::TRANSPARENT };
    ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0, LINE), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, TEXT);
    response
}

/// The one button a screen is about.
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    let (rect, response, galley) = sized_button(ui, label, 16.0, INK, vec2(28.0, 13.0));
    let fill = if response.is_pointer_button_down_on() { ACCENT.gamma_multiply(0.8) } else { ACCENT };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, INK);
    response
}

/// The way out of a session.
pub fn soft_button(ui: &mut Ui, label: &str) -> Response {
    let (rect, response, galley) = sized_button(ui, label, 13.0, ACCENT, vec2(12.0, 0.0));
    let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), 28.0));
    ui.painter().rect_filled(rect, 6.0, if response.hovered() { ACCENT_SOFT.gamma_multiply(1.3) } else { ACCENT_SOFT });
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ACCENT);
    response
}

/// A small square button with a symbol, as in the session bar.
pub fn icon_button(ui: &mut Ui, icon: Icon, on: bool, size: Vec2, help: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if response.hovered() { LINE } else { SURFACE2 };
    ui.painter().rect_filled(rect, 6.0, fill);
    paint_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(14.0, 14.0)), icon, if on { ACCENT } else { TEXT });
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(help)
}

/// A filled dot, for "connected" and "live".
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// A one-pixel line along an edge of `rect`.
pub fn line_bottom(ui: &Ui, rect: Rect) {
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
}

pub fn line_left(ui: &Ui, rect: Rect) {
    ui.painter().vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, LINE));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Computer,
    Server,
    Phone,
    Box,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    UpDown,
    Refresh,
    Sparkles,
    Screens,
    FullScreen,
    Warning,
}

/// The symbol for a kind of device, as Tailscale names its system.
pub fn icon_for(os: &str) -> Icon {
    match os.to_lowercase().as_str() {
        "macos" | "windows" => Icon::Computer,
        "linux" => Icon::Server,
        "ios" | "android" => Icon::Phone,
        _ => Icon::Box,
    }
}

/// Draws a symbol to fill `r`, which should be square.
pub fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, color: Color32) {
    let s = r.width();
    let stroke = Stroke::new((s / 12.0).clamp(1.2, 3.0), color);
    // A point given in a 0–1 square.
    let at = |x: f32, y: f32| pos2(r.left() + x * s, r.top() + y * s);
    let line = |points: &[(f32, f32)]| {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| at(x, y)).collect();
        p.add(Shape::line(points, stroke));
    };
    let outline = |x0: f32, y0: f32, x1: f32, y1: f32| {
        p.rect_stroke(Rect::from_min_max(at(x0, y0), at(x1, y1)), s / 10.0, stroke, StrokeKind::Middle);
    };
    match icon {
        Icon::Computer => {
            outline(0.04, 0.12, 0.96, 0.72);
            line(&[(0.5, 0.72), (0.5, 0.9)]);
            line(&[(0.3, 0.9), (0.7, 0.9)]);
        }
        Icon::Server => {
            outline(0.08, 0.1, 0.92, 0.46);
            outline(0.08, 0.54, 0.92, 0.9);
            p.circle_filled(at(0.24, 0.28), s / 18.0, color);
            p.circle_filled(at(0.24, 0.72), s / 18.0, color);
        }
        Icon::Phone => {
            outline(0.27, 0.04, 0.73, 0.96);
            line(&[(0.44, 0.84), (0.56, 0.84)]);
        }
        Icon::Box => {
            outline(0.1, 0.3, 0.9, 0.92);
            line(&[(0.1, 0.3), (0.26, 0.1), (0.74, 0.1), (0.9, 0.3)]);
            line(&[(0.5, 0.1), (0.5, 0.5)]);
        }
        Icon::ChevronRight => line(&[(0.36, 0.18), (0.68, 0.5), (0.36, 0.82)]),
        Icon::ChevronDown => line(&[(0.18, 0.36), (0.5, 0.68), (0.82, 0.36)]),
        Icon::ChevronUp => line(&[(0.18, 0.64), (0.5, 0.32), (0.82, 0.64)]),
        Icon::UpDown => {
            line(&[(0.26, 0.38), (0.5, 0.14), (0.74, 0.38)]);
            line(&[(0.26, 0.62), (0.5, 0.86), (0.74, 0.62)]);
        }
        Icon::Refresh => {
            // Most of a circle, clockwise from the upper right, and an
            // arrow head where it ends.
            let points: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = (-50.0 + 290.0 * i as f32 / 20.0).to_radians();
                    at(0.5 + 0.38 * a.cos(), 0.5 + 0.38 * a.sin())
                })
                .collect();
            p.add(Shape::line(points, stroke));
            line(&[(0.5, 0.04), (0.76, 0.2), (0.52, 0.4)]);
        }
        Icon::Sparkles => {
            // A four-pointed star, as two thin diamonds.
            for (w, h) in [(0.14, 0.5), (0.5, 0.14)] {
                p.add(Shape::convex_polygon(vec![at(0.5 - w, 0.5), at(0.5, 0.5 - h), at(0.5 + w, 0.5), at(0.5, 0.5 + h)], color, Stroke::NONE));
            }
        }
        Icon::Screens => {
            outline(0.3, 0.08, 0.98, 0.58);
            outline(0.02, 0.36, 0.66, 0.86);
        }
        Icon::FullScreen => {
            line(&[(0.1, 0.4), (0.1, 0.1), (0.4, 0.1)]);
            line(&[(0.6, 0.1), (0.9, 0.1), (0.9, 0.4)]);
            line(&[(0.9, 0.6), (0.9, 0.9), (0.6, 0.9)]);
            line(&[(0.4, 0.9), (0.1, 0.9), (0.1, 0.6)]);
        }
        Icon::Warning => {
            line(&[(0.5, 0.08), (0.96, 0.9), (0.04, 0.9), (0.5, 0.08)]);
            line(&[(0.5, 0.38), (0.5, 0.64)]);
            p.circle_filled(at(0.5, 0.77), s / 22.0, color);
        }
    }
}

/// Text painted at a place, for rows drawn by hand.
pub fn paint_text(p: &egui::Painter, at: Pos2, anchor: Align2, text: &str, size: f32, color: Color32) -> Rect {
    p.text(at, anchor, text, body(size), color)
}

/// A fact painted at a place: `at` is its left edge and its middle.
pub fn paint_fact(p: &egui::Painter, at: Pos2, text: &str, color: Color32) -> Rect {
    let galley = p.layout_job(fact_job(text, color, 10.0));
    let rect = Rect::from_min_size(pos2(at.x, at.y - galley.size().y / 2.0), galley.size());
    p.galley(rect.min, galley, color);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_the_brand_ones() {
        assert_eq!(ACCENT, Color32::from_rgb(0xFF, 0x5A, 0x36));
        assert_eq!(BG, Color32::from_rgb(0x0E, 0x0F, 0x11));
    }

    #[test]
    fn symbols_for_systems() {
        assert_eq!(icon_for("macOS"), Icon::Computer);
        assert_eq!(icon_for("linux"), Icon::Server);
        assert_eq!(icon_for("iOS"), Icon::Phone);
        assert_eq!(icon_for(""), Icon::Box);
    }

    #[test]
    fn facts_are_upper_case() {
        assert_eq!(fact_job("Tailnet · 2 ready", MUTED, 10.0).text, "TAILNET · 2 READY");
    }
}
