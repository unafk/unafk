//! The window: a list of the user's computers, a computer's screen with
//! mouse and keyboard, the Assistants menu and the history pane. It looks
//! and behaves like the Mac client in `apple/Sources/unafk-mac`.
//!
//! - `model`: what the window knows; shared with the assistant side.
//! - `list`, `screen`, `assistants`: what is drawn.
//! - `video`: the picture, on the GPU.
//! - `keymap`: key positions as the codes hosts expect.
//! - `assistant_glue`: the calls into the assistant link and the MCP setup.
//!
//! Not here yet: sound, terminals, virtual and fitted screens, measurements.
//!
//! For trying things: `UNAFK_HOSTS=name=address,…` adds computers to the
//! list, `UNAFK_VIEW_ONLY=1` sends no input at all, `UNAFK_FAKE_HISTORY=1`
//! puts a few made-up calls in the history, and `UNAFK_OPEN=address` (or
//! `address/3` for screen 3) opens a computer as soon as the window is up.

mod assistant_glue;
mod assistants;
mod keymap;
mod list;
mod localtime;
mod model;
mod screen;
mod settings;
mod theme;
mod video;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Frame};
use eframe::{EframeWinitApplication, UserEvent};
use unafk_core::assistant::Access;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::WindowId;

use assistant_glue::Link;
use model::{Model, PRESETS, Phase};
use settings::Settings;

/// What only the drawing code needs to remember.
#[derive(Default)]
pub struct Local {
    show_others: bool,
    show_address: bool,
    address: String,
    /// True in the frame where Enter opened what the address field holds.
    address_entered: bool,
    /// The mouse buttons that went down in the picture and are still down.
    buttons: HashSet<u8>,
}

fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// `address` or `address/screen`, as `UNAFK_OPEN` gives it.
fn open_target(s: &str) -> (&str, u32) {
    match s.rsplit_once('/') {
        Some((address, screen)) => (address, screen.parse().unwrap_or(0)),
        None => (s, 0),
    }
}

pub fn run() {
    let settings = Settings::load();
    let hosts = model::parse_hosts(&std::env::var("UNAFK_HOSTS").unwrap_or_default());
    let preset = PRESETS.iter().position(|p| p.name == settings.preset).unwrap_or(model::DEFAULT_PRESET);
    let model = Model::new(flag("UNAFK_VIEW_ONLY"), hosts, preset);

    let viewport = egui::ViewportBuilder::default()
        .with_title("unafk")
        // The Wayland app id and the X11 class: window rules match on it.
        .with_app_id("unafk")
        .with_inner_size([settings.w, settings.h])
        .with_min_inner_size([940.0, 600.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };

    // eframe runs on an event loop made here, so that key events can be
    // looked at before egui gets them (see `Keys`).
    let result = EventLoop::<UserEvent>::with_user_event().build().map_err(|e| e.to_string()).and_then(|event_loop| {
        let theirs = model.clone();
        let app = eframe::create_native("unafk", options, Box::new(move |cc| Ok(Box::new(Window::new(cc, theirs)))), &event_loop);
        event_loop.run_app(&mut Keys { app, model }).map_err(|e| e.to_string())
    });
    if let Err(e) = result {
        eprintln!("unafk could not open its window: {e}");
        std::process::exit(1);
    }
}

/// Sits between the window system and eframe. A remote desktop needs key
/// positions, both of each modifier, and the Super key; egui's key events
/// have none of the three. So while typing belongs to the other computer,
/// keys are taken here, straight from winit, and egui never sees them:
/// Esc, Tab and Ctrl+C go to the computer and do nothing in this window.
struct Keys<'a> {
    app: EframeWinitApplication<'a>,
    model: Arc<Model>,
}

impl ApplicationHandler<UserEvent> for Keys<'_> {
    fn window_event(&mut self, event_loop: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        match &event {
            // A synthetic press is the window system reporting keys that
            // were already down when the window got the keyboard: not typing.
            WindowEvent::KeyboardInput { event: key, is_synthetic, .. } if !(*is_synthetic && key.state == ElementState::Pressed) => {
                let code = match key.physical_key {
                    PhysicalKey::Code(code) => keymap::android(code),
                    PhysicalKey::Unidentified(_) => None,
                };
                if self.model.key(code, key.state == ElementState::Pressed) {
                    return;
                }
            }
            WindowEvent::Focused(false) => self.model.release_keys(),
            _ => {}
        }
        self.app.window_event(event_loop, window, event);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.app.resumed(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(event_loop, cause);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(event_loop, event);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        self.app.device_event(event_loop, device, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.app.about_to_wait(event_loop);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.app.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.app.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.app.memory_warning(event_loop);
    }
}

/// Everything in the window, from a copy of the state.
fn draw(ui: &mut egui::Ui, model: &Arc<Model>, s: &model::State, local: &mut Local) {
    ui.painter().rect_filled(ui.max_rect(), 0.0, theme::BG);

    // The history is there with or without a computer open.
    if model.history_open.load(Ordering::Relaxed) {
        egui::Panel::right("history")
            .exact_size(360.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(theme::SURFACE).inner_margin(16))
            .show(ui, |ui| {
                theme::line_left(ui, ui.max_rect().expand(16.0));
                assistants::history_pane(ui, model);
            });
    }
    match s.phase {
        Phase::List => list::show(ui, model, s, local),
        _ => screen::show(ui, model, s, local),
    }
}

struct Window {
    model: Arc<Model>,
    link: Link,
    /// The access the link was last told.
    applied: Access,
    local: Local,
    /// The window's size when last drawn, to start with next time.
    size: egui::Vec2,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>, model: Arc<Model>) -> Window {
        theme::apply(&cc.egui_ctx);
        if let Some(state) = &cc.wgpu_render_state {
            video::install(state);
        }
        model.attach(cc.egui_ctx.clone());
        if flag("UNAFK_FAKE_HISTORY") {
            assistants::fake_history(&model);
        }
        model.refresh();
        if let Ok(open) = std::env::var("UNAFK_OPEN") {
            let (address, screen) = open_target(&open);
            model.connect(address, screen);
        }
        let link = Link::new(model.clone());
        // Access is off at every start: a link file from a copy of the app
        // that was killed must not stay behind.
        link.stop();
        assistant_glue::remove_link_file_when_killed();
        Window { model, link, applied: Access::Off, local: Local::default(), size: egui::Vec2::ZERO }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let s = self.model.state();
        draw(ui, &self.model, &s, &mut self.local);

        // Typing belongs to the other computer while its picture is up and
        // nothing of this window is in the way.
        let (focused, fullscreen, size) = ctx.input(|i| {
            let v = i.viewport();
            (v.focused.unwrap_or(true), v.fullscreen.unwrap_or(false), v.inner_rect.map(|r| r.size()))
        });
        self.model.set_takes_keys(s.phase == Phase::Live && focused && !egui::Popup::is_any_open(&ctx));
        if let (Some(size), false) = (size, fullscreen) {
            self.size = size;
        }

        // The link follows the access, whoever changed it.
        let access = self.model.access();
        if access != self.applied {
            self.link.apply(access);
            self.applied = access;
            if let Some(why) = self.link.problem() {
                self.model.set_note(&why);
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self) {
        // Closes the port and removes the link file, so that an assistant
        // finds nothing to talk to once the window is gone.
        self.link.stop();
        self.model.disconnect();
        let preset = PRESETS[self.model.state().preset].name.to_string();
        Settings { w: self.size.x, h: self.size.y, preset }.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the window a few times without a screen or a GPU, as large
    /// as `size`, and returns how many shapes that made.
    fn drawn(model: &Arc<Model>, size: [f32; 2]) -> usize {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut local = Local { show_others: true, show_address: true, ..Default::default() };
        let mut shapes = 0;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())), ..Default::default() };
            let s = model.state();
            let mut out = ctx.run_ui(input, |ui| draw(ui, model, &s, &mut local));
            // The font texture would go to a GPU; there is none here.
            out.textures_delta.clear();
            shapes = out.shapes.len();
        }
        shapes
    }

    fn computer(name: &str, os: &str, online: bool, host: Option<bool>, ssh: Option<bool>) -> unafk_core::tailnet::Computer {
        unafk_core::tailnet::Computer { name: name.into(), address: format!("{name}.example"), os: os.into(), online, host, ssh }
    }

    #[test]
    fn every_screen_draws() {
        let model = Model::new(true, Vec::new(), model::DEFAULT_PRESET);
        let empty = drawn(&model, [1100.0, 700.0]);
        assert!(empty > 5);

        model.change(|s| {
            s.listed = true;
            s.note = "Setup copied.".into();
            s.computers = vec![
                computer("studio", "macOS", true, Some(true), Some(true)),
                computer("attic", "linux", true, Some(false), Some(true)),
                computer("den", "windows", true, None, None),
                computer("shed", "linux", false, Some(false), Some(false)),
                computer("pocket", "iOS", true, Some(false), Some(false)),
            ];
            s.selected = Some("studio.example".into());
        });
        assert!(drawn(&model, [1100.0, 700.0]) > empty, "rows and the chosen computer add to the picture");
        model.change(|s| s.selected = Some("attic.example".into()));
        drawn(&model, [1100.0, 700.0]);
        model.change(|s| s.tailscale_problem = Some("Tailscale is not running.".into()));
        // A window squeezed by a tiling desktop must not bring it down.
        drawn(&model, [300.0, 200.0]);

        assistants::fake_history(&model);
        model.set_access(Access::See);
        drawn(&model, [1100.0, 700.0]);
        drawn(&model, [300.0, 200.0]);

        for phase in [Phase::Connecting, Phase::Retrying, Phase::Failed, Phase::Live] {
            model.change(|s| {
                s.phase = phase;
                s.session_host = "studio.example".into();
                s.status = "The computer closed the connection.".into();
                s.attempt = 2;
                s.facts = "1920×1080 · 60".into();
                s.warning = "no control".into();
            });
            drawn(&model, [1100.0, 700.0]);
            drawn(&model, [300.0, 200.0]);
        }
        model.show(unafk_core::Frame { w: 4, h: 2, nv12: vec![128; 12] });
        drawn(&model, [1100.0, 700.0]);
        model.history().clear();
        drawn(&model, [1100.0, 700.0]);
    }

    #[test]
    fn what_to_open_at_start() {
        assert_eq!(open_target("studio"), ("studio", 0));
        assert_eq!(open_target("192.0.2.1/3"), ("192.0.2.1", 3));
        assert_eq!(open_target("studio/x"), ("studio", 0));
    }
}
