use crate::{
    approval::clean,
    dictate::{self, Dictation},
    listen::Transcriber,
    notes,
    onboarding::{self, Onboarding, WATER},
    overlay::{
        ACCENT, OUT_OF_SIGHT, PANEL, SHADOW, TOP, TRANSPARENT, Voice, Wave, backdrop, show, window,
    },
    pipe::{Said, Told},
    provider::Service,
    stop::Stop,
};
use anyhow::{Context, Result};
use clap::ValueEnum;
use eframe::egui::{self, Align, Color32, Layout, RichText, ViewportCommand, vec2};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

pub(crate) const ICON: &[u8] = include_bytes!("../assets/app.png");
const GREY: Color32 = Color32::from_gray(160);
const ROOM: egui::Vec2 = vec2(640.0, 480.0);
const MARGIN: f32 = if TRANSPARENT { 26.0 } else { 0.0 };
const RESULT: Duration = Duration::from_secs(9);

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Approval {
    Each,
    Risky,
    Away,
}

impl Approval {
    pub const ALL: [Self; 3] = [Self::Each, Self::Risky, Self::Away];

    /// Names the choice.
    /// @return `&'static str` - text for a button
    pub fn label(self) -> &'static str {
        match self {
            Self::Each => "Ask every time",
            Self::Risky => "Ask when risky",
            Self::Away => "I’m away",
        }
    }

    /// Explains the choice.
    /// @return `&'static str` - a few words
    pub fn explain(self) -> &'static str {
        match self {
            Self::Each => "safest",
            Self::Risky => "sending, deleting, buying",
            Self::Away => "a second model decides",
        }
    }

    /// Returns the options for `scubadive run`.
    /// @return `&'static [&'static str]` - the options
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Each => &["--approve", "each"],
            Self::Risky => &["--approve", "risky"],
            Self::Away => &["--afk"],
        }
    }

    /// Returns the choice that follows.
    /// @return `Self` - the next choice
    fn next(self) -> Self {
        match self {
            Self::Each => Self::Risky,
            Self::Risky => Self::Away,
            Self::Away => Self::Each,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub provider: Service,
    pub model: String,
    pub approval: Approval,
    pub speech_model: String,
    #[serde(default)]
    pub background: bool,
}

impl Settings {
    /// Returns the file with the settings.
    /// @return `Result<PathBuf>` - its path
    fn file() -> Result<PathBuf> {
        Ok(notes::folder()?.join("app.json"))
    }

    /// Reads the saved settings.
    /// @return `Option<Self>` - the settings, if there are any
    fn load() -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::file().ok()?).ok()?).ok()
    }

    /// Writes the settings.
    /// @return `Result<()>` - an error if they were not saved
    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(notes::folder()?)?;
        Ok(fs::write(Self::file()?, serde_json::to_vec_pretty(self)?)?)
    }
}

enum Event {
    Told(Told),
    Failed(String),
    Ended,
    Tapped,
    Voice(Option<Voice>),
    Heard(String),
    #[cfg(not(target_os = "linux"))]
    SetUp,
    #[cfg(not(target_os = "linux"))]
    Quit,
}

#[derive(Clone)]
struct Events {
    to: Sender<Event>,
    ctx: egui::Context,
}

impl Events {
    /// Queues an event and wakes the window.
    /// @param event `Event` - the event
    fn send(&self, event: Event) {
        let _ = self.to.send(event);
        self.ctx.request_repaint();
    }

    /// Turns each line of an output into an event.
    /// @param output `impl Read + Send + 'static` - where lines come from
    /// @param read `impl Fn(&str) -> Option<Event> + Send + 'static` - turns a line into an event
    /// @param last `Option<Event>` - event once it closes
    fn follow(
        &self,
        output: impl Read + Send + 'static,
        read: impl Fn(&str) -> Option<Event> + Send + 'static,
        last: Option<Event>,
    ) {
        let events = self.clone();
        thread::spawn(move || {
            let lines = BufReader::new(output).lines().map_while(Result::ok);
            for event in lines.filter_map(|line| read(&line)).chain(last) {
                events.send(event);
            }
        });
    }
}

struct Task {
    child: Child,
    input: ChildStdin,
}

impl Task {
    /// Starts a task in its own process.
    /// @param task `&str` - what to do
    /// @param settings `&Settings` - provider, model and approval
    /// @param app `Option<String>` - the only app to work in, in the background
    /// @param events `&Events` - where messages go
    /// @return `Result<Self>` - the running task
    fn start(
        task: &str,
        settings: &Settings,
        app: Option<String>,
        events: &Events,
    ) -> Result<Self> {
        let provider = settings.provider.to_possible_value();
        let provider = provider.context("unknown provider")?;
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["run", "--piped", "--delay", "0"])
            .args(["--provider", provider.get_name()])
            .args(settings.approval.args());
        if !settings.model.trim().is_empty() {
            command.args(["--model", settings.model.trim()]);
        }
        if let Some(app) = app {
            command.args(["--app", &app]);
        }
        let mut child = command
            .args(["--", task])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take().context("no pipe to the task")?;
        let failed = |line: &str| {
            line.strip_prefix("error: ")
                .map(|e| Event::Failed(e.into()))
        };
        let told = |line: &str| serde_json::from_str(line).ok().map(Event::Told);
        let (errors, output) = (child.stderr.take(), child.stdout.take());
        events.follow(errors.context("no messages")?, failed, None);
        events.follow(output.context("no output")?, told, Some(Event::Ended));
        Ok(Self { child, input })
    }

    /// Sends the task one message.
    /// @param said `&Said` - the message
    fn say(&mut self, said: &Said) {
        let line = serde_json::to_string(said).unwrap_or_default();
        let _ = writeln!(self.input, "{line}");
    }

    /// Closes the input, which stops the process.
    fn end(self) {
        let Self { mut child, input } = self;
        drop(input);
        thread::spawn(move || child.wait());
    }
}

#[derive(Clone)]
enum Mode {
    Hidden,
    Ask,
    Working,
    Approve {
        action: String,
        why: String,
        reason: String,
    },
    Question(String),
    Result {
        success: bool,
        text: String,
        since: Instant,
    },
}

struct Bar {
    settings: Settings,
    setup: Option<Onboarding>,
    mode: Mode,
    voice: Option<Voice>,
    wave: Wave,
    status: String,
    input: String,
    focus_input: bool,
    focused: bool,
    task: Option<Task>,
    failed: Option<String>,
    last: String,
    started: Instant,
    before: Option<front::App>,
    listening: Stop,
    size: egui::Vec2,
    events: Events,
    inbox: Receiver<Event>,
    #[cfg(not(target_os = "linux"))]
    _tray: Option<tray_icon::TrayIcon>,
}

/// Runs setup once, then a bar that stays out of sight until it is needed.
/// @return `Result<()>` - an error if the window did not open
pub fn run() -> Result<()> {
    let viewport = window(vec2(1.0, 1.0)).with_override_redirect(false);
    show(viewport, Bar::new)
}

impl Bar {
    /// Builds the bar, and opens setup if it is needed.
    /// @param ctx `&egui::Context` - the egui context
    /// @return `Self` - the bar
    fn new(ctx: &egui::Context) -> Self {
        look(ctx);
        let (to, inbox) = mpsc::channel();
        let events = Events {
            to,
            ctx: ctx.clone(),
        };
        let saved = Settings::load();
        let settings = saved.clone().unwrap_or(Settings {
            provider: Service::detect(),
            model: String::new(),
            approval: Approval::Each,
            speech_model: String::new(),
            background: false,
        });
        let mut bar = Self {
            setup: None,
            settings,
            mode: Mode::Hidden,
            voice: None,
            wave: Wave::default(),
            status: String::new(),
            input: String::new(),
            focus_input: false,
            focused: false,
            task: None,
            failed: None,
            last: String::new(),
            started: Instant::now(),
            before: None,
            listening: Stop::default(),
            size: vec2(1.0, 1.0),
            #[cfg(not(target_os = "linux"))]
            _tray: tray(&events)
                .inspect_err(|e| eprintln!("No menu bar icon: {e:#}."))
                .ok(),
            events,
            inbox,
        };
        if saved.is_none() {
            bar.set_up(0);
        } else if !onboarding::allowed() {
            bar.set_up(onboarding::PERMISSIONS);
        } else {
            bar.listen();
            bar.events.send(Event::Tapped);
        }
        bar
    }

    /// Opens setup.
    /// @param step `usize` - page to start at
    fn set_up(&mut self, step: usize) {
        self.mode = Mode::Hidden;
        self.setup = Some(Onboarding::new(self.settings.clone(), step));
        front::take();
    }

    /// Waits for the key: a tap opens the bar, holding it records.
    fn listen(&mut self) {
        self.listening.trigger();
        self.listening = Stop::default();
        let model = self.settings.speech_model.trim();
        let transcriber = match model.is_empty() {
            true => Transcriber::built_in(),
            false => Some(Transcriber::Local {
                model: model.into(),
            }),
        };
        let (stop, events) = (self.listening.clone(), self.events.clone());
        thread::spawn(move || {
            let Ok(key) = dictate::DEFAULT_KEY.parse() else {
                return;
            };
            while !stop.requested() {
                let result = Dictation {
                    transcriber: transcriber.as_ref(),
                    key,
                    show: &mut |voice| events.send(Event::Voice(voice)),
                    tapped: &mut || events.send(Event::Tapped),
                    deliver: &mut |text| {
                        events.send(Event::Heard(text.to_owned()));
                        Ok(None)
                    },
                    stop: &stop,
                }
                .run();
                if let Err(e) = result {
                    eprintln!("The key does not work yet: {e:#}");
                }
                stop.sleep(Duration::from_secs(3));
            }
        });
    }

    /// Opens the input and takes the keyboard.
    fn ask(&mut self) {
        self.mode = Mode::Ask;
        self.focus_input = true;
        self.before = front::take().or(self.before.take());
    }

    /// Returns the keyboard to the app that had it.
    fn give_back(&mut self) {
        if let Some(app) = self.before.take() {
            front::give_back(&app);
        }
    }

    /// Shows the running task, or hides the bar.
    fn rest(&mut self) {
        self.mode = match self.task {
            Some(_) => Mode::Working,
            None => Mode::Hidden,
        };
        self.give_back();
    }

    /// Names the app to work in without the pointer, if that is chosen.
    /// @return `Option<String>` - the app that was in front
    fn background_app(&self) -> Option<String> {
        let app = self.before.as_ref().filter(|_| self.settings.background);
        app.and_then(front::name)
    }

    /// Starts a task, or tells the running one something.
    fn submit(&mut self) {
        let text = clean(std::mem::take(&mut self.input).trim(), usize::MAX);
        if text.is_empty() {
            return;
        }
        let app = self.background_app();
        self.give_back();
        if let Some(task) = &mut self.task {
            task.say(&Said::Text(text));
            self.mode = Mode::Working;
            return;
        }
        let again = ["again", "do it again", "repeat"];
        let text = match text.to_lowercase().trim_end_matches(['.', '!']) {
            said if again.contains(&said) && !self.last.is_empty() => self.last.clone(),
            _ => text,
        };
        self.failed = None;
        self.status.clone_from(&text);
        self.last.clone_from(&text);
        self.started = Instant::now();
        match Task::start(&text, &self.settings, app, &self.events) {
            Ok(task) => {
                self.task = Some(task);
                self.mode = Mode::Working;
            }
            Err(e) => self.finish(false, format!("{e:#}")),
        }
    }

    /// Answers the running task.
    /// @param said `&Said` - the answer
    fn decide(&mut self, said: &Said) {
        if let Some(task) = &mut self.task {
            task.say(said);
        }
        self.rest();
    }

    /// Shows a result.
    /// @param success `bool` - false shows it as a problem
    /// @param text `String` - the result
    fn finish(&mut self, success: bool, text: String) {
        self.mode = Mode::Result {
            success,
            text,
            since: Instant::now(),
        };
    }

    /// Updates the bar after an event.
    /// @param event `Event` - the event
    /// @param ctx `&egui::Context` - the egui context
    fn handle(&mut self, event: Event, ctx: &egui::Context) {
        match event {
            Event::Told(Told::Status(status)) => {
                if !status.is_empty() {
                    self.status = status;
                }
                if matches!(self.mode, Mode::Approve { .. } | Mode::Question(_)) {
                    self.mode = Mode::Working;
                }
            }
            Event::Told(Told::Approve {
                action,
                why,
                reason,
            }) => {
                self.mode = Mode::Approve {
                    action,
                    why,
                    reason,
                }
            }
            Event::Told(Told::Question(question)) => {
                self.ask();
                self.mode = Mode::Question(question);
            }
            Event::Told(Told::Done { success, summary }) => self.finish(success, summary),
            Event::Failed(why) => self.failed = Some(why),
            Event::Ended => {
                if let Some(task) = self.task.take() {
                    task.end();
                }
                if let Some(why) = self.failed.take() {
                    self.finish(false, why);
                } else if !matches!(self.mode, Mode::Result { .. } | Mode::Ask) {
                    self.finish(false, "Stopped.".into());
                }
            }
            Event::Tapped if self.setup.is_some() => {}
            Event::Tapped => match self.mode {
                Mode::Ask => self.rest(),
                Mode::Approve { .. } | Mode::Question(_) => {}
                _ => self.ask(),
            },
            Event::Voice(voice) => self.voice = voice,
            Event::Heard(text) => {
                self.input = text;
                match (&self.mode, self.settings.approval) {
                    (Mode::Approve { .. }, _) => {}
                    _ if self.task.is_some() => self.submit(),
                    (_, Approval::Each) => self.submit(),
                    _ => self.ask(),
                }
            }
            #[cfg(not(target_os = "linux"))]
            Event::SetUp => self.set_up(0),
            #[cfg(not(target_os = "linux"))]
            Event::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
        ctx.request_repaint();
    }

    /// Tells whether the bar has something to show.
    /// @return `bool` - true if it does
    fn visible(&self) -> bool {
        let hidden = matches!(self.mode, Mode::Hidden)
            || cfg!(target_os = "linux") && matches!(self.mode, Mode::Working);
        self.setup.is_none() && (self.voice.is_some() || !hidden)
    }

    /// Draws what the bar shows.
    /// @param ui `&mut egui::Ui` - where to draw
    fn contents(&mut self, ui: &mut egui::Ui) {
        if let Some(voice) = self.voice.clone() {
            self.voice_row(ui, &voice);
            return;
        }
        match self.mode.clone() {
            Mode::Hidden => {}
            Mode::Ask => self.ask_row(ui),
            Mode::Working => {
                ui.horizontal(|ui| {
                    helmet(ui, 26.0);
                    ui.label(RichText::new(shorten(&self.status, 58)).size(14.5));
                    pulse(ui);
                    let seconds = self.started.elapsed().as_secs();
                    let time = format!("{}:{:02}", seconds / 60, seconds % 60);
                    ui.label(RichText::new(time).size(12.5).color(GREY));
                    keycap(ui, "esc");
                });
            }
            Mode::Approve {
                action,
                why,
                reason,
            } => self.approval(ui, &action, &why, &reason),
            Mode::Question(question) => {
                ui.set_width(440.0);
                ui.horizontal(|ui| {
                    helmet(ui, 26.0);
                    ui.add(egui::Label::new(RichText::new(question).size(15.0)).wrap());
                });
                ui.add_space(6.0);
                if self.input_field(ui, "Your answer", 440.0) {
                    let answer = std::mem::take(&mut self.input);
                    self.decide(&Said::Text(clean(answer.trim(), usize::MAX)));
                }
            }
            Mode::Result {
                success,
                text,
                since,
            } => {
                let shown = ui.horizontal(|ui| {
                    ui.set_max_width(460.0);
                    helmet(ui, 26.0);
                    let color = if success { Color32::WHITE } else { ACCENT };
                    let text = RichText::new(shorten(&text, 420)).size(14.5).color(color);
                    ui.add(egui::Label::new(text).wrap().selectable(false));
                });
                let response = shown.response.interact(egui::Sense::click());
                let again = !success && !self.last.is_empty() && {
                    let button = ui.horizontal(|ui| {
                        ui.add_space(26.0);
                        ui.button(RichText::new("Try again").size(13.0))
                    });
                    button.inner.clicked()
                };
                if again {
                    self.input = self.last.clone();
                    self.submit();
                } else if response.clicked() {
                    self.ask();
                } else if response.hovered() {
                    self.finish(success, text);
                } else if since.elapsed() > RESULT {
                    self.rest();
                }
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    /// Draws the input for a task.
    /// @param ui `&mut egui::Ui` - where to draw
    fn ask_row(&mut self, ui: &mut egui::Ui) {
        let running = self.task.is_some();
        ui.horizontal(|ui| {
            helmet(ui, 30.0);
            let hint = match running {
                true => "Tell it something",
                false => "What should I do?",
            };
            let send = self.input_field(ui, hint, 380.0);
            let label = RichText::new(self.settings.approval.label());
            let chip = egui::Button::new(label.size(12.0).color(GREY));
            let chip = chip.fill(Color32::from_white_alpha(14)).corner_radius(12);
            if !running && ui.add(chip).clicked() {
                self.settings.approval = self.settings.approval.next();
                self.save_settings();
            }
            if cfg!(target_os = "macos") && !running {
                let place = match (self.settings.background, self.background_app()) {
                    (_, Some(app)) => format!("Only {app}"),
                    (true, None) => "Only the app in front".into(),
                    (false, None) => "Whole screen".into(),
                };
                let chip = egui::Button::new(RichText::new(place).size(12.0).color(GREY));
                let chip = chip.fill(Color32::from_white_alpha(14)).corner_radius(12);
                let tip = "Only: works in that app without your pointer, so you can keep working";
                if ui.add(chip).on_hover_text(tip).clicked() {
                    self.settings.background = !self.settings.background;
                    self.save_settings();
                }
            }
            if send {
                self.submit();
            } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.rest();
            }
        });
    }

    /// Saves the settings, or says why not.
    fn save_settings(&self) {
        if let Err(e) = self.settings.save() {
            eprintln!("Not saved: {e:#}");
        }
    }

    /// Draws the text input.
    /// @param ui `&mut egui::Ui` - where to draw
    /// @param hint `&str` - text while it is empty
    /// @param width `f32` - width in points
    /// @return `bool` - true when the user presses Enter
    fn input_field(&mut self, ui: &mut egui::Ui, hint: &str, width: f32) -> bool {
        let edit = egui::TextEdit::singleline(&mut self.input)
            .frame(egui::Frame::NONE)
            .font(egui::FontId::proportional(17.0))
            .hint_text(RichText::new(hint).color(GREY))
            .margin(vec2(4.0, 6.0))
            .desired_width(width);
        let edit = ui.add(edit);
        if std::mem::take(&mut self.focus_input) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
            edit.request_focus();
        }
        edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }

    /// Draws a request for approval.
    /// @param ui `&mut egui::Ui` - where to draw
    /// @param action `&str` - what will happen
    /// @param why `&str` - the model's reason
    /// @param reason `&str` - why the user is asked
    fn approval(&mut self, ui: &mut egui::Ui, action: &str, why: &str, reason: &str) {
        ui.set_width(400.0);
        ui.horizontal_top(|ui| {
            helmet(ui, 26.0);
            ui.vertical(|ui| {
                let action = RichText::new(action).size(16.0).color(Color32::WHITE);
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(action).wrap());
                    });
                let said = match why.is_empty() {
                    true => format!("Asking because {reason}."),
                    false => format!("The model says: {why}\nAsking because {reason}."),
                };
                let said = RichText::new(said).size(12.5).color(GREY);
                ui.add(egui::Label::new(said).wrap());
            });
        });
        ui.add_space(8.0);
        let button = |text: &str, fill, width| {
            let text = RichText::new(text).size(14.0).color(Color32::WHITE);
            let button = egui::Button::new(text).fill(fill).corner_radius(12);
            button.min_size(vec2(width, 34.0))
        };
        let quiet = Color32::from_white_alpha(20);
        ui.horizontal(|ui| {
            ui.add_space(26.0);
            if ui.add(button("Stop", Color32::TRANSPARENT, 0.0)).clicked() {
                self.decide(&Said::Stop);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(button("Allow", WATER, 84.0)).clicked() {
                    self.decide(&Said::Allow);
                }
                if ui.add(button("Don’t", quiet, 84.0)).clicked() {
                    self.decide(&Said::Deny);
                }
            });
        });
    }

    /// Draws the state of voice input.
    /// @param ui `&mut egui::Ui` - where to draw
    /// @param voice `&Voice` - what to show
    fn voice_row(&mut self, ui: &mut egui::Ui, voice: &Voice) {
        self.wave.update(voice.level, ui.input(|i| i.time));
        ui.horizontal(|ui| {
            ui.label(RichText::new(&voice.emoji).size(19.0));
            if voice.level.is_some() {
                let (area, _) = ui.allocate_exact_size(Wave::SIZE, egui::Sense::hover());
                self.wave.draw(ui.painter(), area);
            } else if voice.text.is_empty() {
                pulse(ui);
            } else {
                ui.label(RichText::new(&voice.text).size(14.5));
            }
            if voice.escapable {
                keycap(ui, "esc");
            }
        });
    }
}

impl eframe::App for Bar {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        backdrop()
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(event) = self.inbox.try_recv() {
            self.handle(event, ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(setup) = &mut self.setup {
            let mut closed = false;
            let done = setup.show(&ctx, &mut closed);
            if done {
                self.settings = setup.settings.clone();
            }
            if done || closed {
                self.setup = None;
                if Settings::load().is_none() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                self.listen();
                if done {
                    self.ask();
                }
            }
        }
        let focused = ui.input(|i| i.focused);
        if self.focused && !focused && matches!(self.mode, Mode::Ask) {
            self.before = None;
            self.rest();
        }
        self.focused = focused;
        let visible = self.visible();
        if visible {
            let space = egui::Rect::from_min_size(egui::Pos2::ZERO, ROOM);
            ui.set_clip_rect(space);
            let builder = egui::UiBuilder::new().max_rect(space);
            let shown = ui.scope_builder(builder, |ui| {
                egui::Frame::new()
                    .fill(PANEL)
                    .corner_radius(if TRANSPARENT { 24 } else { 0 })
                    .stroke(egui::Stroke::new(1.0, Color32::from_white_alpha(28)))
                    .shadow(if TRANSPARENT {
                        SHADOW
                    } else {
                        egui::Shadow::NONE
                    })
                    .outer_margin(MARGIN)
                    .inner_margin(vec2(14.0, 9.0))
                    .show(ui, |ui| self.contents(ui))
                    .response
                    .rect
                    .size()
            });
            let size = shown.inner.ceil();
            if (size - self.size).abs().max_elem() > 1.0 {
                self.size = size;
                ctx.request_repaint();
            }
        }
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(ROOM);
        let place = match visible {
            true => egui::pos2((monitor.x - self.size.x) / 2.0, TOP - MARGIN),
            false => OUT_OF_SIGHT,
        };
        let aside = !visible || self.voice.is_some() || matches!(self.mode, Mode::Working);
        for command in [
            ViewportCommand::InnerSize(self.size),
            ViewportCommand::OuterPosition(place),
            ViewportCommand::MousePassthrough(aside),
            ViewportCommand::ContentProtected(true),
        ] {
            ctx.send_viewport_cmd(command);
        }
    }
}

/// Draws the logo.
/// @param ui `&mut egui::Ui` - where to draw
/// @param size `f32` - width in points
pub(crate) fn helmet(ui: &mut egui::Ui, size: f32) {
    let icon = egui::Image::from_bytes("bytes://icon.png", ICON);
    ui.add(icon.fit_to_exact_size(vec2(size, size)));
}

/// Shows that something is happening.
/// @param ui `&mut egui::Ui` - where to draw
fn pulse(ui: &mut egui::Ui) {
    let (area, _) = ui.allocate_exact_size(vec2(26.0, 16.0), egui::Sense::hover());
    let time = ui.input(|i| i.time) as f32;
    for i in 0..3 {
        let phase = (time * 5.0 - i as f32 * 0.8).sin() * 0.5 + 0.5;
        let at = egui::pos2(area.left() + 4.0 + i as f32 * 9.0, area.center().y);
        let color = ACCENT.gamma_multiply(0.3 + 0.7 * phase);
        ui.painter().circle_filled(at, 2.6, color);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

/// Draws the name of a key.
/// @param ui `&mut egui::Ui` - where to draw
/// @param key `&str` - the name
fn keycap(ui: &mut egui::Ui, key: &str) {
    let cap = egui::Frame::new().fill(Color32::from_white_alpha(24));
    cap.corner_radius(6)
        .inner_margin(vec2(6.0, 2.0))
        .show(ui, |ui| ui.label(RichText::new(key).size(11.0).color(GREY)));
}

/// Cuts a text and marks the cut.
/// @param text `&str` - the text
/// @param max `usize` - most characters
/// @return `String` - the short text
fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// Sets the style of the bar.
/// @param ctx `&egui::Context` - the egui context
fn look(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        let visuals = &mut style.visuals;
        visuals.override_text_color = Some(Color32::WHITE);
        visuals.selection.bg_fill = WATER;
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            widget.corner_radius = 12.into();
            widget.expansion = 0.0;
            widget.bg_stroke = egui::Stroke::NONE;
        }
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.item_spacing = vec2(10.0, 6.0);
    });
}

#[cfg(target_os = "macos")]
mod front {
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
    };

    pub(super) type App = Retained<NSRunningApplication>;

    /// Comes to the front.
    /// @return `Option<App>` - the app that was there
    pub(super) fn take() -> Option<App> {
        let main = MainThreadMarker::new()?;
        let before = NSWorkspace::sharedWorkspace().frontmostApplication();
        #[expect(
            deprecated,
            reason = "the replacement does not come forward on its own"
        )]
        NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
        before.filter(|app| app.processIdentifier() != std::process::id().cast_signed())
    }

    /// Returns the keyboard to an app.
    /// @param app `&App` - the app
    pub(super) fn give_back(app: &App) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }

    /// Names an app.
    /// @param app `&App` - the app
    /// @return `Option<String>` - its name
    pub(super) fn name(app: &App) -> Option<String> {
        Some(app.localizedName()?.to_string())
    }
}

#[cfg(target_os = "windows")]
mod front {
    pub(super) type App = isize;

    #[link(name = "user32")]
    unsafe extern "system" {
        safe fn GetForegroundWindow() -> isize;
        safe fn SetForegroundWindow(window: isize) -> i32;
    }

    /// Comes to the front.
    /// @return `Option<App>` - the app that was there
    pub(super) fn take() -> Option<App> {
        Some(GetForegroundWindow()).filter(|window| *window != 0)
    }

    /// Returns the keyboard to an app.
    /// @param app `&App` - the app
    pub(super) fn give_back(app: &App) {
        SetForegroundWindow(*app);
    }

    /// Names an app; only the macOS bar works in the background.
    /// @param _ `&App` - not used here
    /// @return `Option<String>` - none
    pub(super) fn name(_: &App) -> Option<String> {
        None
    }
}

#[cfg(target_os = "linux")]
mod front {
    pub(super) type App = ();

    /// Comes to the front.
    /// @return `Option<App>` - the app that was there
    pub(super) fn take() -> Option<App> {
        None
    }

    /// Returns the keyboard to an app.
    /// @param () `&App` - not used here
    pub(super) fn give_back((): &App) {}

    /// Names an app; only the macOS bar works in the background.
    /// @param () `&App` - not used here
    /// @return `Option<String>` - none
    pub(super) fn name((): &App) -> Option<String> {
        None
    }
}

/// Adds the menu bar or tray icon.
/// @param events `&Events` - where its clicks go
/// @return `Result<tray_icon::TrayIcon>` - the icon, removed when dropped
#[cfg(not(target_os = "linux"))]
fn tray(events: &Events) -> Result<tray_icon::TrayIcon> {
    use tray_icon::{
        Icon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem},
    };
    let (ask, setup, quit) = (
        MenuItem::new("New task", true, None),
        MenuItem::new("Set up again", true, None),
        MenuItem::new("Quit", true, None),
    );
    let menu = Menu::with_items(&[&ask, &setup, &quit])?;
    let (events, ask, setup) = (events.clone(), ask.into_id(), setup.into_id());
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        events.send(match event.id {
            id if id == ask => Event::Tapped,
            id if id == setup => Event::SetUp,
            _ => Event::Quit,
        });
    })));
    let image = match cfg!(target_os = "macos") {
        true => include_bytes!("../assets/tray.png"),
        false => ICON,
    };
    let image = eframe::icon_data::from_png_bytes(image)?;
    let icon = TrayIconBuilder::new()
        .with_tooltip("ScubaDive")
        .with_menu(Box::new(menu));
    let image = Icon::from_rgba(image.rgba, image.width, image.height)?;
    #[cfg(target_os = "macos")]
    let icon = icon.with_icon_templated(image);
    #[cfg(not(target_os = "macos"))]
    let icon = icon.with_icon(image);
    Ok(icon.build()?)
}
