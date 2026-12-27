//! The Assistants menu and the history pane. What they are for is in
//! AGENTS.md under "Assistants in the app (MCP)".

use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Align, Layout, Ui, vec2};
use unafk_core::assistant::{Access, Record, history};

use super::model::{Model, State};
use super::theme::{self, ERR, FAINT, LINE, MUTED, TEXT, WARN};
use super::{assistant_glue, localtime};

/// The menu for what coding assistants on this computer may do, and for
/// setting one up. Shown under `button`.
pub fn menu(button: &egui::Response, model: &Arc<Model>, s: &State) {
    egui::Popup::menu(button).show(|ui| {
        ui.set_min_width(250.0);
        for access in Access::ALL {
            if ui.radio(s.access == access, format!("Assistants: {}", access.label())).clicked() {
                model.set_access(access);
            }
        }
        ui.separator();
        let open = model.history_open.load(Ordering::Relaxed);
        if ui.button(if open { "Hide history" } else { "Show history" }).clicked() {
            model.history_open.store(!open, Ordering::Relaxed);
        }
        ui.separator();
        if ui.button("Add unafk to Claude Code").clicked() {
            assistant_glue::add(model.clone(), "claude");
        }
        if ui.button("Add unafk to Codex").clicked() {
            assistant_glue::add(model.clone(), "codex");
        }
        if ui.button("Copy the setup for another assistant").clicked() {
            ui.ctx().copy_text(assistant_glue::setup());
            model.set_note("Setup copied.");
        }
    });
}

/// The button under the list of computers.
pub fn list_button(ui: &mut Ui, model: &Arc<Model>, s: &State) {
    let color = if s.access == Access::Off { FAINT } else { WARN };
    let button = theme::fact_button(ui, &format!("Assistants · {}", s.access.label()), color);
    menu(&button, model, s);
}

/// What the session bar says while assistants have access.
pub fn bar_note(s: &State) -> Option<String> {
    if s.access == Access::Off {
        return None;
    }
    Some(if !s.note.is_empty() {
        s.note.clone()
    } else if s.access == Access::Control {
        "Assistants can control".into()
    } else {
        "Assistants can see".into()
    })
}

/// A few made-up calls, for looking at the pane without an assistant
/// (`UNAFK_FAKE_HISTORY=1`).
pub fn fake_history(model: &Model) {
    let calls: [(&str, serde_json::Value, &str, bool, &str); 6] = [
        ("status", serde_json::json!({}), "See which computers there are", true, "Assistant access: see and control."),
        ("connect", serde_json::json!({"computer": "studio"}), "Open the studio computer", true, "Connected to studio."),
        ("screenshot", serde_json::json!({}), "Look at the screen", true, "1280×720."),
        ("click", serde_json::json!({"x": 640, "y": 400}), "Open the File menu", true, "Clicked. Take a screenshot to see the result."),
        ("type", serde_json::json!({"text": "hello"}), "Write a greeting in the document that is open, to check that typing works", true, "Typed 5 characters."),
        ("key", serde_json::json!({"keys": "ctrl+nothing"}), "Save the document", false, "Unknown key or shortcut. Examples: enter, esc, tab, cmd+space, ctrl+alt+t, f5."),
    ];
    for (tool, args, goal, ok, text) in calls {
        model.history().add(Record {
            n: 0,
            t: history::now_utc(),
            tool: tool.into(),
            args,
            goal: goal.into(),
            ok,
            text: text.into(),
            ms: 120,
            computer: "studio".into(),
            client: "claude-code".into(),
        });
    }
}

/// "Assistant history": every call that reached the app, newest at the
/// bottom. It follows new rows unless the user has scrolled up.
pub fn history_pane(ui: &mut Ui, model: &Arc<Model>) {
    ui.horizontal(|ui| {
        theme::text(ui, "Assistant history", 15.0, TEXT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::fact_button(ui, "Close", FAINT).clicked() {
                model.history_open.store(false, Ordering::Relaxed);
            }
            ui.add_space(6.0);
            if theme::fact_button(ui, "Clear", MUTED).clicked() {
                model.history().clear();
            }
        });
    });
    ui.add_space(4.0);
    let records = model.history().all();
    if records.is_empty() {
        theme::text(ui, "Nothing yet. What an assistant does through unafk is listed here.", 13.0, MUTED);
        return;
    }
    let offset = localtime::offset_seconds();
    egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        for r in &records {
            row(ui, r, offset);
        }
    });
}

fn row(ui: &mut Ui, r: &Record, offset: i64) {
    let width = ui.available_width();
    let (line, _) = ui.allocate_exact_size(vec2(width, 9.0), egui::Sense::hover());
    ui.painter().hline(line.x_range(), line.center().y, egui::Stroke::new(1.0, LINE));
    ui.horizontal(|ui| {
        theme::fact(ui, &localtime::hms(&r.t, offset), MUTED);
        if !r.client.is_empty() {
            theme::fact(ui, &r.client, FAINT);
        }
        if !r.ok {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| theme::fact(ui, "Failed", ERR));
        }
    });
    let wrapped = |ui: &mut Ui, text: &str, font: egui::FontId, color| {
        ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap().selectable(false));
    };
    wrapped(ui, &r.short(), egui::FontId::monospace(13.0), if r.ok { TEXT } else { ERR });
    if !r.goal.is_empty() {
        wrapped(ui, &r.goal, theme::body(13.0), MUTED);
    }
    if !r.ok && !r.text.is_empty() {
        wrapped(ui, &r.text, theme::body(12.0), ERR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::model::DEFAULT_PRESET;

    #[test]
    fn what_the_bar_says() {
        let m = Model::new(false, Vec::new(), DEFAULT_PRESET);
        assert_eq!(bar_note(&m.state()), None);
        m.set_access(Access::See);
        assert_eq!(bar_note(&m.state()).as_deref(), Some("Assistants can see"));
        m.set_access(Access::Control);
        assert_eq!(bar_note(&m.state()).as_deref(), Some("Assistants can control"));
        m.set_note("Assistant clicked");
        assert_eq!(bar_note(&m.state()).as_deref(), Some("Assistant clicked"));
    }

    #[test]
    fn made_up_history() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        fake_history(&m);
        let all = m.history().all();
        assert_eq!(all.len(), 6);
        assert_eq!(all[3].short(), "click 640,400");
        assert!(!all[5].ok);
        assert!(m.history_open.load(Ordering::Relaxed));
    }
}
