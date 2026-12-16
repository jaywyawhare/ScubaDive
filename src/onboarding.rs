use crate::{
    app::{Approval, Settings},
    dictate,
    http::save_key,
    provider::Service,
    stop::trusted,
};
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, pos2, vec2};

pub const WATER: Color32 = Color32::from_rgb(28, 54, 224);
const FOAM: Color32 = Color32::from_rgb(246, 244, 236);
const PALE: Color32 = Color32::from_rgb(184, 196, 255);
const ROW: Color32 = Color32::from_rgb(52, 76, 232);
const SIZE: egui::Vec2 = vec2(460.0, 620.0);
pub const PERMISSIONS: usize = 2;
const LAST: usize = 3;
const LOW: f32 = 42.0;
const TALL: f32 = 64.0;
const OTHERS: [(Service, &str); 6] = [
    (
        Service::Anthropic,
        "Uses a key, or the ant command, signed in.",
    ),
    (Service::Openai, ""),
    (Service::Gemini, ""),
    (Service::Openrouter, ""),
    (Service::Ollama, "Runs on this computer."),
    (Service::Demo, "Shows how it looks. Nothing is clicked."),
];

/// The setup that runs once, and again when the user asks for it.
pub struct Onboarding {
    pub settings: Settings,
    step: usize,
    key: String,
    problem: String,
    installed: [bool; Service::HARNESSES.len()],
    others: bool,
}

impl Onboarding {
    pub fn new(settings: Settings, step: usize) -> Self {
        Self {
            installed: Service::HARNESSES.map(|s| s.command().is_ok()),
            others: !Service::HARNESSES.contains(&settings.provider),
            settings,
            step,
            key: String::new(),
            problem: String::new(),
        }
    }

    /// Shows the window; returns true once the user is done.
    pub fn show(&mut self, ctx: &egui::Context, closed: &mut bool) -> bool {
        let window = egui::ViewportBuilder::default()
            .with_title("ScubaDive")
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false)
            .with_icon(eframe::icon_data::from_png_bytes(crate::app::ICON).unwrap_or_default());
        let mut done = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("setup"), window, |ui, _| {
            *closed = ui.input(|i| i.viewport().close_requested());
            look(ui);
            ui.painter()
                .rect_filled(ui.max_rect().expand(40.0), 0.0, WATER);
            let page = ui.max_rect().shrink2(vec2(40.0, 36.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
                ui.set_min_size(page.size());
                done = self.page(ui);
            });
        });
        done
    }

    fn page(&mut self, ui: &mut egui::Ui) -> bool {
        match self.step {
            0 => welcome(ui),
            1 => self.model(ui),
            2 => permissions(ui),
            _ => self.habits(ui),
        }
        let name = match self.step {
            0 => "Set up",
            LAST => "Start",
            _ => "Continue",
        };
        let mut done = false;
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            let text = RichText::new(name).color(WATER).size(16.0);
            let button = egui::Button::new(text).fill(FOAM).corner_radius(14);
            let next = ui.add_sized(vec2(ui.available_width(), 48.0), button);
            ui.add_space(14.0);
            dots(ui, self.step);
            if !self.problem.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&self.problem).color(FOAM).size(13.0));
            }
            if next.clicked() {
                done = self.next();
            }
        });
        done
    }

    fn next(&mut self) -> bool {
        self.problem.clear();
        if self.step == 1 {
            let service = self.settings.provider;
            if Service::HARNESSES.contains(&service)
                && let Err(e) = service.check()
            {
                self.problem = format!("{}: {e:#}", service.label());
                return false;
            }
            if needs_model(service) && self.settings.model.trim().is_empty() {
                self.problem = "Enter the name of a model that can see images.".into();
                return false;
            }
            if let (Some(var), false) = (service.preset().1, self.key.trim().is_empty())
                && let Err(e) = save_key(var, &self.key)
            {
                self.problem = format!("The key was not saved: {e:#}");
                return false;
            }
            self.key.clear();
        }
        if self.step == LAST {
            match self.settings.save() {
                Ok(()) => return true,
                Err(e) => self.problem = format!("Not saved: {e:#}"),
            }
            return false;
        }
        self.step += if self.step == 1 && !cfg!(target_os = "macos") {
            2
        } else {
            1
        };
        false
    }

    fn model(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Use what you have",
            "It sees your screen while a task runs.",
        );
        for (service, installed) in Service::HARNESSES.into_iter().zip(self.installed) {
            let note = if installed { "Found" } else { "Not installed" };
            self.choice(ui, service, note);
        }
        ui.add_space(4.0);
        let text = RichText::new("Or an API key or local model").size(14.0);
        let link = ui.add(egui::Button::new(text.color(PALE)).frame(false));
        if link
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.others = !self.others;
        }
        if !self.others {
            return;
        }
        for pair in OTHERS.chunks(3) {
            ui.columns(3, |sides| {
                for (ui, (service, _)) in sides.iter_mut().zip(pair) {
                    self.choice(ui, *service, "");
                }
            });
        }
        ui.add_space(8.0);
        let service = self.settings.provider;
        if let Some((_, note)) = OTHERS.iter().find(|(s, n)| *s == service && !n.is_empty()) {
            ui.label(RichText::new(*note).size(14.0).color(PALE));
            ui.add_space(4.0);
        }
        if service.preset().1.is_some() {
            field(
                ui,
                &mut self.key,
                "API key, kept in your password store",
                true,
            );
        }
        if needs_model(service) {
            field(ui, &mut self.settings.model, "Model name", false);
        }
    }

    fn choice(&mut self, ui: &mut egui::Ui, service: Service, note: &str) {
        let height = if self.others { LOW } else { TALL };
        let chosen = self.settings.provider == service;
        if row(ui, service.label(), note, chosen, height).clicked() && !chosen {
            self.settings.provider = service;
            self.settings.model.clear();
            self.key.clear();
            self.problem.clear();
        }
    }

    fn habits(&mut self, ui: &mut egui::Ui) {
        title(ui, "One key does it all", "It works from any app.");
        let key = match dictate::DEFAULT_KEY {
            "ROption" => "right ⌥",
            _ => "right Ctrl",
        };
        for (press, effect) in [
            (format!("Tap {key}"), "type a task"),
            (format!("Hold {key}"), "say a task"),
            ("Hold esc".into(), "stop"),
        ] {
            ui.horizontal(|ui| {
                let cap = egui::Frame::new().fill(FOAM).corner_radius(7);
                cap.inner_margin(vec2(10.0, 5.0)).show(ui, |ui| {
                    ui.label(RichText::new(press).color(WATER).size(13.5));
                });
                ui.add_space(4.0);
                ui.label(effect);
            });
        }
        field(
            ui,
            &mut self.settings.speech_model,
            "For voice: path to a whisper.cpp model",
            false,
        );
        ui.add_space(12.0);
        ui.label(RichText::new("Before it acts").size(17.0).color(FOAM));
        for choice in Approval::ALL {
            let chosen = self.settings.approval == choice;
            if row(ui, choice.label(), choice.explain(), chosen, LOW).clicked() {
                self.settings.approval = choice;
            }
        }
    }
}

fn needs_model(service: Service) -> bool {
    !matches!(service, Service::Anthropic | Service::Demo) && !Service::HARNESSES.contains(&service)
}

fn look(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.visuals.override_text_color = Some(FOAM);
    style.visuals.weak_text_color = Some(PALE);
    style.visuals.extreme_bg_color = ROW;
    style.visuals.selection.bg_fill = PALE.gamma_multiply(0.5);
    style.visuals.text_cursor.stroke.color = FOAM;
    style.spacing.item_spacing = vec2(8.0, 8.0);
}

fn welcome(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(84.0);
        let icon = egui::Image::from_bytes("bytes://icon.png", crate::app::ICON);
        ui.add(icon.fit_to_exact_size(vec2(168.0, 168.0)));
        ui.add_space(10.0);
        ui.label(RichText::new("ScubaDive").size(38.0));
        ui.add_space(2.0);
        ui.label(
            RichText::new("Say it. It’s done on your screen.")
                .size(16.5)
                .color(PALE),
        );
    });
}

#[cfg(target_os = "macos")]
fn permissions(ui: &mut egui::Ui) {
    use std::process::Command;
    title(
        ui,
        "Let it see and click",
        "macOS asks for both. Turn ScubaDive on in each list.",
    );
    let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_";
    let screen = core_graphics::access::ScreenCaptureAccess;
    for (name, effect, allowed, list) in [
        (
            "Screen recording",
            "to see your screen",
            screen.preflight(),
            "ScreenCapture",
        ),
        (
            "Accessibility",
            "to click and type",
            trusted(),
            "Accessibility",
        ),
    ] {
        let note = if allowed { "Allowed" } else { effect };
        if row(ui, name, note, allowed, TALL).clicked() && !allowed {
            if list == "ScreenCapture" {
                screen.request();
            } else {
                crate::stop::key_state();
            }
            let _ = Command::new("/usr/bin/open")
                .arg(format!("{pane}{list}"))
                .spawn();
        }
    }
    ui.add_space(6.0);
    ui.label(RichText::new("Click a row to open its list. Reopen ScubaDive after you allow screen recording.\n\nAlready on, but not allowed here? Remove ScubaDive from the list with the minus button, then click the row again.").color(PALE).size(13.0));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

/// Tells whether the system lets this app see the screen and act.
pub fn allowed() -> bool {
    #[cfg(target_os = "macos")]
    let sees = core_graphics::access::ScreenCaptureAccess.preflight();
    #[cfg(not(target_os = "macos"))]
    let sees = true;
    sees && trusted()
}

#[cfg(not(target_os = "macos"))]
fn permissions(_: &mut egui::Ui) {}

fn title(ui: &mut egui::Ui, text: &str, note: &str) {
    ui.add_space(18.0);
    ui.label(RichText::new(text).size(27.0));
    ui.label(RichText::new(note).size(14.5).color(PALE));
    ui.add_space(12.0);
}

/// Draws a choice; the chosen one is light.
fn row(ui: &mut egui::Ui, name: &str, note: &str, chosen: bool, height: f32) -> egui::Response {
    let (area, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    let (fill, text, weak) = match (chosen, response.hovered()) {
        (true, _) => (FOAM, WATER, WATER),
        (false, true) => (ROW.gamma_multiply(1.25), FOAM, PALE),
        (false, false) => (ROW, FOAM, PALE),
    };
    let painter = ui.painter();
    painter.rect_filled(area, 12.0, fill);
    let font = |size| egui::FontId::proportional(size);
    let left = pos2(area.left() + 16.0, area.center().y);
    let right = pos2(area.right() - 16.0, area.center().y);
    painter.text(left, egui::Align2::LEFT_CENTER, name, font(15.0), text);
    painter.text(right, egui::Align2::RIGHT_CENTER, note, font(13.0), weak);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, secret: bool) {
    let edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(PALE))
        .password(secret)
        .margin(vec2(16.0, 11.0));
    ui.add(edit.desired_width(f32::INFINITY));
}

fn dots(ui: &mut egui::Ui, step: usize) {
    let size = vec2(4.0 * 14.0, 8.0);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    for i in 0..=LAST {
        let color = if i == step {
            FOAM
        } else {
            PALE.gamma_multiply(0.45)
        };
        let at = pos2(area.left() + 7.0 + i as f32 * 14.0, area.center().y);
        ui.painter().circle_filled(at, 3.0, color);
    }
}
