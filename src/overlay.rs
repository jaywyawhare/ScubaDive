use crate::{
    action::{Point, Shape},
    approval::clean,
    screen::Area,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Color32, ViewportBuilder, ViewportCommand, ViewportId};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

const HIDDEN_FROM_CAPTURE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

pub trait Stage {
    fn status(&mut self, text: &str);
    /// Frames an area in OS coordinates, or removes the frame.
    fn mark(&mut self, area: Option<Area>);
    /// Draws in OS coordinates, or removes the drawing.
    fn draw(&mut self, drawing: Option<Drawing>);
    /// Gets out of the way of a screenshot.
    fn clear_for_capture(&mut self);
    fn restore(&mut self);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    pub shape: Shape,
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub label: String,
}

impl Drawing {
    pub fn new(shape: Shape, from: Point, to: Point, label: &str) -> Self {
        Self {
            shape,
            from: [from.x, from.y],
            to: [to.x, to.y],
            label: clean(label, 60),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    pub emoji: String,
    pub text: String,
    pub escapable: bool,
    pub level: Option<f32>,
}

impl Voice {
    pub fn new(emoji: &str, text: &str) -> Self {
        Self {
            emoji: emoji.into(),
            text: text.into(),
            escapable: false,
            level: None,
        }
    }

    pub fn listening(level: f32, hands_free: bool) -> Self {
        Self {
            escapable: hands_free,
            level: Some(level),
            ..Self::new("🎙️", "")
        }
    }

    pub fn transcribing() -> Self {
        Self::new("💬", "")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    voice: Option<Voice>,
    number: u64,
    status: String,
    mark: Option<[f64; 4]>,
    #[serde(default)]
    drawing: Option<Drawing>,
    away: bool,
}

pub struct Overlay {
    child: Child,
    stdin: ChildStdin,
    shown: Receiver<u64>,
    state: State,
    failed: bool,
}

impl Overlay {
    pub fn start(monitor: Area) -> Result<Self> {
        ensure!(
            !crate::desktop::is_wayland(),
            "Wayland does not let programs place windows over others"
        );
        let mut child = Command::new(std::env::current_exe()?)
            .arg("overlay")
            .arg(serde_json::to_string(&numbers(monitor))?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().context("no pipe to the overlay")?;
        let stdout = child.stdout.take().context("no pipe from the overlay")?;
        let (tx, shown) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.parse().is_ok_and(|n| tx.send(n).is_err()) {
                    break;
                }
            }
        });
        let mut overlay = Self {
            child,
            stdin,
            shown,
            state: State::default(),
            failed: false,
        };
        overlay.send();
        ensure!(
            overlay.wait(Duration::from_secs(10)),
            "its window did not appear"
        );
        Ok(overlay)
    }

    pub fn voice(&mut self, voice: Option<Voice>) {
        self.state.voice = voice;
        self.send();
    }

    fn send(&mut self) {
        self.state.number += 1;
        let line = serde_json::to_string(&self.state).unwrap_or_default();
        self.failed |= writeln!(self.stdin, "{line}").is_err();
    }

    /// Waits until the newest state is on screen.
    fn wait(&mut self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        while !self.failed {
            let left = end.saturating_duration_since(Instant::now());
            match self.shown.recv_timeout(left) {
                Ok(n) if n >= self.state.number => return true,
                Ok(_) => {}
                Err(_) => self.failed = true,
            }
        }
        false
    }

    /// Sends the state and closes an overlay that does not answer.
    fn send_and_wait(&mut self) {
        if self.failed {
            return;
        }
        self.send();
        if !self.wait(Duration::from_secs(2)) {
            eprintln!("  the overlay stopped working and was closed");
            let _ = self.child.kill();
        }
    }
}

impl Stage for Overlay {
    fn status(&mut self, text: &str) {
        self.state.status = clean(text, 90);
        self.send();
    }

    fn mark(&mut self, area: Option<Area>) {
        if self.state.mark != area.map(numbers) {
            self.state.mark = area.map(numbers);
            self.send_and_wait();
        }
    }

    fn draw(&mut self, drawing: Option<Drawing>) {
        self.state.drawing = drawing;
        self.send_and_wait();
    }

    fn clear_for_capture(&mut self) {
        if !HIDDEN_FROM_CAPTURE {
            self.state.away = true;
            self.send_and_wait();
        }
    }

    fn restore(&mut self) {
        if self.state.away {
            self.state.away = false;
            self.send();
        }
    }
}

impl Stage for Rc<RefCell<Overlay>> {
    fn status(&mut self, text: &str) {
        self.borrow_mut().status(text);
    }

    fn mark(&mut self, area: Option<Area>) {
        self.borrow_mut().mark(area);
    }

    fn draw(&mut self, drawing: Option<Drawing>) {
        self.borrow_mut().draw(drawing);
    }

    fn clear_for_capture(&mut self) {
        self.borrow_mut().clear_for_capture();
    }

    fn restore(&mut self) {
        self.borrow_mut().restore();
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn numbers(a: Area) -> [f64; 4] {
    [a.x, a.y, a.width, a.height]
}

const LINE: f32 = 3.0;
const WAVE: usize = 26;
const WAVE_STEP: f32 = 5.0;
const WAVE_INTERVAL: f64 = 0.045;
const DOTS_WIDTH: f32 = 34.0;
const PILL_HEIGHT: f32 = 44.0;
const PADDING: f32 = 16.0;
const GAP: f32 = 11.0;
const EMOJI: f32 = 21.0;
const MAX_TEXT: f32 = 380.0;
pub const TOP: f32 = 40.0;
const TRANSPARENT: bool = cfg!(any(target_os = "macos", target_os = "windows"));
const CANVAS: egui::Vec2 = egui::vec2(580.0, 92.0);
const UI_FONTS: [&str; 2] = [
    "/System/Library/Fonts/SFNS.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
];
pub const ACCENT: Color32 = Color32::from_rgb(255, 122, 26);
pub const PANEL: Color32 = Color32::from_rgb(17, 17, 19);
pub const OUT_OF_SIGHT: egui::Pos2 = egui::pos2(-20_000.0, -20_000.0);

/// Runs the overlay process until its parent ends.
pub fn run_window(monitor: &str) -> Result<()> {
    let monitor: [f64; 4] = serde_json::from_str(monitor)?;
    let state = Arc::new(Mutex::new(State::default()));
    let options = eframe::NativeOptions {
        viewport: window(CANVAS)
            .with_transparent(TRANSPARENT)
            .with_title("ScubaDive"),
        renderer: eframe::Renderer::Glow,
        event_loop_builder: Some(Box::new(|_builder| {
            #[cfg(target_os = "macos")]
            {
                use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
                _builder
                    .with_activation_policy(ActivationPolicy::Accessory)
                    .with_activate_ignoring_other_apps(false);
            }
        })),
        ..Default::default()
    };
    let theirs = state.clone();
    let started = eframe::run_native(
        "ScubaDive",
        options,
        Box::new(move |creation| {
            let ctx = creation.egui_ctx.clone();
            use_system_font(&ctx);
            thread::spawn(move || {
                for line in std::io::stdin().lines().map_while(Result::ok) {
                    if let Ok(new) = serde_json::from_str(&line) {
                        *theirs.lock().unwrap_or_else(|e| e.into_inner()) = new;
                        ctx.request_repaint();
                    }
                }
                std::process::exit(0);
            });
            Ok(Box::new(Window {
                monitor,
                state,
                pill: Pill::default(),
                wave: Wave::default(),
                drawn: 0,
                reported: 0,
                protected: false,
            }))
        }),
    );
    started.map_err(|e| anyhow::anyhow!("{e}"))
}

/// Configures a window that takes no focus or clicks.
pub fn window(size: egui::Vec2) -> ViewportBuilder {
    let window = ViewportBuilder::default()
        .with_decorations(false)
        .with_resizable(false)
        .with_active(false)
        .with_taskbar(false)
        .with_has_shadow(false)
        .with_mouse_passthrough(true)
        .with_always_on_top()
        .with_min_inner_size(egui::vec2(1.0, 1.0))
        .with_inner_size(size)
        .with_position(OUT_OF_SIGHT);
    if cfg!(target_os = "linux") {
        window.with_override_redirect(true)
    } else {
        window
    }
}

struct Window {
    monitor: [f64; 4],
    state: Arc<Mutex<State>>,
    pill: Pill,
    wave: Wave,
    drawn: u64,
    reported: u64,
    protected: bool,
}

impl eframe::App for Window {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if TRANSPARENT {
            [0.0; 4]
        } else {
            PANEL.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.drawn > self.reported {
            println!("{}", self.drawn);
            self.reported = self.drawn;
        }
        if !self.protected {
            ctx.send_viewport_cmd(ViewportCommand::ContentProtected(true));
            self.protected = true;
        }
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let scale = if cfg!(target_os = "macos") {
            1.0
        } else {
            ctx.native_pixels_per_point().unwrap_or(1.0)
        };
        let points = |[x, y, w, h]: [f64; 4]| {
            let min = egui::pos2(x as f32 / scale, y as f32 / scale);
            egui::Rect::from_min_size(min, egui::vec2(w as f32 / scale, h as f32 / scale))
        };
        let monitor = points(self.monitor);
        let wanted = match &state.voice {
            Some(voice) => Some(Pill::from(voice)),
            None if state.status.is_empty() => None,
            None => Some(Pill {
                emoji: "🤖".into(),
                text: state.status.clone(),
                escapable: true,
                content: Content::Text,
            }),
        };
        let wanted = wanted.filter(|_| !state.away);
        let visible = wanted.is_some();
        if let Some(pill) = wanted {
            self.pill = pill;
        }
        let level = state.voice.as_ref().and_then(|voice| voice.level);
        self.wave.update(level, ui.input(|i| i.time));
        let opacity = ctx.animate_bool_with_time(egui::Id::unique("shown"), visible, 0.14);
        let size = if TRANSPARENT {
            CANVAS
        } else {
            egui::vec2(self.pill.width(ui), PILL_HEIGHT)
        };
        let place = if visible || (TRANSPARENT && opacity > 0.0) {
            let top = monitor.top() + TOP - (size.y - PILL_HEIGHT) / 2.0;
            egui::pos2(monitor.center().x - size.x / 2.0, top)
        } else if TRANSPARENT {
            OUT_OF_SIGHT
        } else {
            monitor.min - size + egui::vec2(1.0, 1.0)
        };
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place));
        let opacity = if TRANSPARENT { opacity } else { 1.0 };
        self.pill.draw(ui, size, opacity, &self.wave);
        if visible && !matches!(self.pill.content, Content::Text) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        let drawing = state.drawing.filter(|_| !state.away).map(|d| {
            let at = |[x, y]: [f64; 2]| points([x, y, 0.0, 0.0]).min;
            (at(d.from), at(d.to), d)
        });
        let framed = match &drawing {
            Some((from, to, _)) if !TRANSPARENT => Some(egui::Rect::from_two_pos(*from, *to)),
            _ => state.mark.filter(|_| !state.away).map(points),
        };
        if let Some((from, to, drawing)) = drawing.filter(|_| TRANSPARENT) {
            show_drawing(&ctx, from, to, &drawing);
        }
        for (i, side) in framed.into_iter().flat_map(sides).enumerate() {
            let builder = window(side.size()).with_position(side.min);
            ctx.show_viewport_immediate(ViewportId::from_hash_of(i), builder, |ui, _| {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::ContentProtected(true));
                ui.painter()
                    .rect_filled(ui.max_rect().expand(50.0), 0.0, ACCENT);
            });
        }
        if state.number > self.drawn {
            self.drawn = state.number;
            ctx.request_repaint();
        }
    }
}

/// Puts the system's interface font first, if it can be read.
pub fn use_system_font(ctx: &egui::Context) {
    let Some(font) = UI_FONTS.iter().find_map(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    let font = Arc::new(egui::FontData::from_owned(font));
    fonts.font_data.insert("system".into(), font);
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        family.insert(0, "system".into());
    }
    ctx.set_fonts(fonts);
}

#[derive(Default)]
pub struct Wave {
    levels: VecDeque<f32>,
    peak: f32,
    pushed: f64,
}

impl Wave {
    pub const SIZE: egui::Vec2 = egui::vec2(WAVE as f32 * WAVE_STEP, PILL_HEIGHT - 18.0);

    /// Keeps the loudest level of each interval, or clears all if not listening.
    pub fn update(&mut self, level: Option<f32>, now: f64) {
        let Some(level) = level else {
            self.levels.clear();
            return;
        };
        self.peak = self.peak.max(level);
        if now - self.pushed >= WAVE_INTERVAL {
            self.levels.push_back(self.peak);
            if self.levels.len() > WAVE {
                self.levels.pop_front();
            }
            (self.peak, self.pushed) = (0.0, now);
        }
    }

    pub fn draw(&self, painter: &egui::Painter, area: egui::Rect) {
        let empty = WAVE - self.levels.len();
        for i in 0..WAVE {
            let level = i.checked_sub(empty).map_or(0.0, |i| self.levels[i]);
            let height = (level.sqrt() * 62.0).clamp(3.0, area.height());
            let x = area.left() + (i as f32 + 0.5) * WAVE_STEP;
            let bar = egui::Rect::from_center_size(
                egui::pos2(x, area.center().y),
                egui::vec2(2.6, height),
            );
            let edge = ((i + 1) as f32 / 8.0).min(1.0);
            let color = Color32::WHITE.gamma_multiply(edge);
            painter.rect_filled(bar, 1.3, color);
        }
    }
}

#[derive(Default)]
enum Content {
    #[default]
    Text,
    Wave,
    Dots,
}

#[derive(Default)]
struct Pill {
    emoji: String,
    text: String,
    escapable: bool,
    content: Content,
}

impl From<&Voice> for Pill {
    fn from(voice: &Voice) -> Self {
        Self {
            emoji: voice.emoji.clone(),
            text: voice.text.clone(),
            escapable: voice.escapable,
            content: match voice.level {
                Some(_) => Content::Wave,
                None if voice.text.is_empty() => Content::Dots,
                None => Content::Text,
            },
        }
    }
}

impl Pill {
    fn galley(&self, ui: &egui::Ui) -> Arc<egui::Galley> {
        let font = egui::FontId::proportional(14.5);
        let mut job =
            egui::text::LayoutJob::simple_singleline(self.text.clone(), font, Color32::WHITE);
        job.wrap = egui::text::TextWrapping::truncate_at_width(MAX_TEXT);
        ui.painter().layout_job(job)
    }

    fn chip(ui: &egui::Ui) -> Arc<egui::Galley> {
        let font = egui::FontId::proportional(11.0);
        ui.painter()
            .layout_no_wrap("esc".into(), font, Color32::from_gray(165))
    }

    fn content_width(&self, ui: &egui::Ui) -> f32 {
        match self.content {
            Content::Text => self.galley(ui).size().x,
            Content::Wave => WAVE as f32 * WAVE_STEP,
            Content::Dots => DOTS_WIDTH,
        }
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        let chip = if self.escapable {
            GAP + Self::chip(ui).size().x + 12.0
        } else {
            0.0
        };
        2.0 * PADDING + EMOJI + GAP + self.content_width(ui) + chip
    }

    fn draw(&self, ui: &egui::Ui, canvas: egui::Vec2, opacity: f32, wave: &Wave) {
        let ctx = ui.ctx();
        let mut painter = ui
            .painter()
            .with_clip_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, canvas));
        painter.set_opacity(opacity);
        let width = if TRANSPARENT {
            ctx.animate_value_with_time(egui::Id::unique("width"), self.width(ui), 0.12)
        } else {
            canvas.x
        };
        let size = egui::vec2(width, PILL_HEIGHT);
        let pill = egui::Rect::from_center_size((canvas / 2.0).to_pos2(), size);
        let round = PILL_HEIGHT / 2.0;
        if TRANSPARENT {
            let shadow = egui::Shadow {
                offset: [0, 4],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(110),
            };
            painter.add(shadow.as_shape(pill, round));
            painter.rect_filled(pill, round, PANEL);
            let edge = egui::Stroke::new(1.0, Color32::from_white_alpha(28));
            painter.rect_stroke(pill, round, edge, egui::StrokeKind::Inside);
        } else {
            painter.rect_filled(pill.expand(1.0), 0.0, PANEL);
        }

        let middle = pill.center().y;
        let emoji = egui::pos2(pill.left() + PADDING + EMOJI / 2.0, middle);
        let font = egui::FontId::proportional(EMOJI);
        let center = egui::Align2::CENTER_CENTER;
        painter.text(emoji, center, &self.emoji, font, Color32::WHITE);

        let painter = painter.with_clip_rect(pill);
        let left = pill.left() + PADDING + EMOJI + GAP;
        match self.content {
            Content::Text => {
                let galley = self.galley(ui);
                let at = egui::pos2(left, middle - galley.size().y / 2.0);
                painter.galley(at, galley, Color32::WHITE);
            }
            Content::Wave => {
                let center = egui::pos2(left + Wave::SIZE.x / 2.0, middle);
                wave.draw(&painter, egui::Rect::from_center_size(center, Wave::SIZE));
            }
            Content::Dots => {
                let time = ui.input(|i| i.time) as f32;
                for i in 0..3 {
                    let phase = (time * 6.0 - i as f32 * 0.8).sin() * 0.5 + 0.5;
                    let at = egui::pos2(left + 5.0 + i as f32 * 12.0, middle - phase * 3.0);
                    let color = Color32::WHITE.gamma_multiply(0.35 + 0.65 * phase);
                    painter.circle_filled(at, 3.2, color);
                }
            }
        }
        if self.escapable {
            let galley = Self::chip(ui);
            let size = galley.size() + egui::vec2(12.0, 5.0);
            let min = egui::pos2(pill.right() - PADDING + 4.0 - size.x, middle - size.y / 2.0);
            let chip = egui::Rect::from_min_size(min, size);
            painter.rect_filled(chip, 6.0, Color32::from_white_alpha(24));
            painter.galley(min + egui::vec2(6.0, 2.5), galley, Color32::WHITE);
        }
    }
}

/// Draws a shape and its label in a window just large enough.
fn show_drawing(ctx: &egui::Context, from: egui::Pos2, to: egui::Pos2, drawing: &Drawing) {
    const MARGIN: egui::Vec2 = egui::vec2(240.0, 60.0);
    let canvas = egui::Rect::from_two_pos(from, to).expand2(MARGIN);
    let builder = window(canvas.size())
        .with_transparent(true)
        .with_position(canvas.min);
    ctx.show_viewport_immediate(ViewportId::from_hash_of("drawing"), builder, |ui, _| {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::ContentProtected(true));
        let (from, to) = (from - canvas.min.to_vec2(), to - canvas.min.to_vec2());
        let area = egui::Rect::from_two_pos(from, to);
        let stroke = egui::Stroke::new(LINE + 1.0, ACCENT);
        let painter = ui.painter();
        match drawing.shape {
            Shape::Arrow => {
                let back = (from - to).normalized() * 16.0;
                painter.line_segment([from, to], stroke);
                for turn in [0.55, -0.55] {
                    let side = egui::emath::Rot2::from_angle(turn) * back;
                    painter.line_segment([to, to + side], stroke);
                }
            }
            Shape::Circle => {
                painter.add(egui::epaint::EllipseShape::stroke(
                    area.center(),
                    area.size() / 2.0 * 1.2,
                    stroke,
                ));
            }
            Shape::Highlight => {
                painter.rect_filled(area, 6.0, ACCENT.gamma_multiply(0.28));
            }
        }
        if drawing.label.is_empty() {
            return;
        }
        let font = egui::FontId::proportional(14.5);
        let text = painter.layout_no_wrap(drawing.label.clone(), font, Color32::WHITE);
        let size = text.size() + egui::vec2(20.0, 12.0);
        let center = match drawing.shape {
            Shape::Arrow => from + egui::vec2(0.0, if to.y < from.y { 24.0 } else { -24.0 }),
            _ => area.center_bottom() + egui::vec2(0.0, 24.0 + area.height() * 0.1),
        };
        let place = egui::Rect::from_center_size(center, size);
        painter.rect_filled(place, size.y / 2.0, PANEL);
        painter.galley(place.min + egui::vec2(10.0, 6.0), text, Color32::WHITE);
    });
}

/// Returns four thin bars around the target.
fn sides(target: egui::Rect) -> [egui::Rect; 4] {
    let o = target.expand(LINE + 3.0);
    let bar = |x, y, w, h| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
    [
        bar(o.left(), o.top(), o.width(), LINE),
        bar(o.left(), o.bottom() - LINE, o.width(), LINE),
        bar(o.left(), o.top(), LINE, o.height()),
        bar(o.right() - LINE, o.top(), LINE, o.height()),
    ]
}
