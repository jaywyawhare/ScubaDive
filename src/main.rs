use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use device_query::Keycode;
use scubadive::{
    action::{self, Coordinates, Tool},
    agent::{self, Agent, Options, Outcome},
    app,
    approval::{Decision, LocalPerson, Person, clean, confirm_task},
    desktop::{self, AppWindow, Desktop, Instead, NativeDesktop},
    dictate::{self, Dictation},
    http::{key, save_key},
    instant,
    listen::{Ears, Microphone, Transcriber},
    mcp, notes,
    overlay::{self, Overlay, Stage, Voice},
    pipe::{Pipe, PipeStage, Told, tell},
    policy::Approvals,
    provider::{self, Anthropic, ClaudeCode, OpenAi, Provider, Scripted, Service},
    review::{self, Reviewer},
    screen::{Area, Detail},
    speech::{Engine, Speak, Speaker, SpeechService, SystemVoice, speakable},
    stop::{self, Stop},
    video::Recorder,
};
use std::{
    cell::RefCell,
    fs::{self, File},
    io,
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    time::Duration,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the bar at the top of the screen. The same as no command.
    App,
    /// Give the model a task.
    Run(Box<Run>),
    /// Let Claude Code, Codex or another MCP client use this computer.
    Mcp {
        #[command(flatten)]
        desk: Desk,
        /// When to ask before acting.
        #[arg(long, value_enum, default_value = "each")]
        approve: Approvals,
    },
    /// Save a service's key in the system's password store. An empty one is removed.
    Key { service: Service },
    /// Save a task to run as `@name`, or list the saved tasks.
    Save {
        #[arg(requires = "task")]
        name: Option<String>,
        task: Option<String>,
    },
    /// Save a note that every task gets, or list the notes.
    Remember {
        note: Option<String>,
        /// App that the note is about.
        #[arg(long, requires = "note")]
        app: Option<String>,
    },
    /// Check permissions, monitors and credentials without touching anything.
    Doctor,
    /// Try out a voice.
    Say {
        text: String,
        #[command(flatten)]
        speech: Speech,
    },
    /// Record one sentence and print what was heard.
    Listen {
        #[command(flatten)]
        hearing: Hearing,
    },
    /// Type what you say into any app: hold a key to talk, or double-tap it.
    Dictate {
        #[command(flatten)]
        hearing: Hearing,
        /// Key to hold, such as ROption, RControl or F8.
        #[arg(long, default_value = dictate::DEFAULT_KEY)]
        key: Keycode,
        /// Do not draw the status bar.
        #[arg(long)]
        no_overlay: bool,
    },
    /// List the focused app's controls as a model sees them.
    Elements {
        /// Seconds before reading the app.
        #[arg(long, default_value_t = 3)]
        delay: u64,
    },
    /// Draw the overlay.
    #[command(hide = true)]
    Overlay { monitor: String },
    /// Save a screenshot as a model sees it.
    Screenshot {
        file: PathBuf,
        #[arg(long)]
        monitor: Option<usize>,
        #[arg(long, value_enum, default_value = "standard")]
        detail: Detail,
    },
}

#[derive(Args)]
struct Desk {
    /// Use only this app's window, in the background. It must be open.
    #[arg(long, conflicts_with = "monitor")]
    app: Option<String>,
    /// Monitor number from `doctor`. Default: primary.
    #[arg(long)]
    monitor: Option<usize>,
    /// Screenshot size.
    #[arg(long, value_enum, default_value = "standard")]
    detail: Detail,
    /// Do not read controls through the accessibility API.
    #[arg(long)]
    no_elements: bool,
    /// Do not draw the status bar and target frame.
    #[arg(long)]
    no_overlay: bool,
    /// Show the actions but do not perform them.
    #[arg(long)]
    dry_run: bool,
    /// Append actions to this file, without typed text.
    #[arg(long)]
    log: Option<PathBuf>,
}

impl Desk {
    /// Opens the desktop; with `guide`, the user does the steps.
    fn open(&self, guide: Option<&Stop>) -> Result<Box<dyn Desktop>> {
        let (monitor, detail) = (self.monitor, self.detail);
        Ok(match &self.app {
            Some(name) => self.through(AppWindow::new(name, detail)?, guide),
            None => self.through(NativeDesktop::new(monitor, detail, true)?, guide),
        })
    }

    fn through<D: Desktop + 'static>(&self, desktop: D, guide: Option<&Stop>) -> Box<dyn Desktop> {
        match guide {
            _ if self.dry_run => Box::new(Instead::dry_run(desktop)),
            Some(stop) => Box::new(Instead::the_user(desktop, stop.clone())),
            None => Box::new(desktop),
        }
    }

    fn overlay(&self) -> SharedOverlay {
        open_overlay(self.no_overlay, desktop::monitor_area(self.monitor))
    }

    fn log(&self) -> Result<Option<File>> {
        let mut options = fs::OpenOptions::new();
        let options = options.create(true).append(true);
        let file = self.log.as_ref().map(|p| options.open(p)).transpose();
        file.context("could not open the log")
    }

    fn announce(&self, receiver: &str) {
        let what = match &self.app {
            Some(app) => format!("Only the window of {app} is"),
            None => "Screenshots of the chosen monitor are".into(),
        };
        eprintln!("{what} sent to {receiver}.");
    }
}

/// Says how to stop, and that nothing asks first if that is so.
fn warn(stop: &Stop, unchecked: bool, piped: bool) {
    if unchecked {
        eprintln!("WARNING: nothing will ask for approval.");
    }
    let escape = match stop.on_held_escape() {
        true => "hold Escape",
        false if piped => "press Stop",
        false => "press Ctrl-C here",
    };
    eprintln!("Stop at any time: {escape}.");
}

#[derive(Args)]
struct Run {
    /// What to do, or `@name` of a saved task. Optional with --listen.
    task: Option<String>,
    /// Take the task and answers by voice.
    #[arg(long)]
    listen: bool,
    #[command(flatten)]
    hearing: Hearing,
    #[arg(
        long,
        value_enum,
        default_value_t = Service::detect(),
        env = "SCUBADIVE_PROVIDER"
    )]
    provider: Service,
    /// Model name. Required except for claude-code, codex and anthropic.
    #[arg(long, env = "SCUBADIVE_MODEL")]
    model: Option<String>,
    /// Service address. Required for custom.
    #[arg(long, env = "SCUBADIVE_BASE_URL")]
    base_url: Option<String>,
    /// Reasoning effort, passed to the service unchanged.
    #[arg(long)]
    effort: Option<String>,
    /// Claude only: faster output, at twice the price.
    #[arg(long)]
    fast: bool,
    /// When to ask before acting.
    #[arg(
        long,
        value_enum,
        default_value = "each",
        default_value_if("afk", "true", "risky")
    )]
    approve: Approvals,
    /// Run while you are away: a second model approves instead of you. With `--approve auto`,
    /// nothing is checked.
    #[arg(long, conflicts_with_all = ["listen", "chat"])]
    afk: bool,
    /// Model that approves with --afk. Default: the same model.
    #[arg(long, requires = "afk", env = "SCUBADIVE_REVIEW_MODEL")]
    review_model: Option<String>,
    /// Point at each step and let you do it.
    #[arg(long, conflicts_with_all = ["afk", "approve", "dry_run", "no_overlay"])]
    show_me: bool,
    /// Keep going: type here to steer, or to give the next task.
    #[arg(long)]
    chat: bool,
    /// Talk to the bar through pipes, and stop when they close.
    #[arg(long, hide = true)]
    piped: bool,
    /// How the model gives positions. Default depends on the provider.
    #[arg(long, value_enum)]
    coordinates: Option<Coordinates>,
    #[command(flatten)]
    desk: Desk,
    #[arg(long, default_value_t = 40, value_parser = clap::value_parser!(u32).range(1..=90))]
    max_turns: u32,
    /// Seconds before the first screenshot.
    #[arg(long, default_value_t = 3)]
    delay: u64,
    /// Send frames of what changed between turns, checked this often per second.
    #[arg(long, num_args = 0..=1, default_missing_value = "2", conflicts_with = "app", value_parser = clap::value_parser!(u32).range(1..=10))]
    video: Option<u32>,
    /// For models without tool use: read actions from JSON replies.
    #[arg(long)]
    text_actions: bool,
    /// Do not retry declined requests on another Claude model.
    #[arg(long)]
    no_fallback: bool,
    /// What to say aloud.
    #[arg(long, value_enum, default_value = "off", env = "SCUBADIVE_SPEAK")]
    speak: Speak,
    #[command(flatten)]
    speech: Speech,
}

#[derive(Args)]
struct Hearing {
    /// whisper.cpp model file for local speech recognition.
    #[arg(long, env = "SCUBADIVE_WHISPER_MODEL")]
    whisper_model: Option<PathBuf>,
    /// OpenAI-compatible transcription service. Needs --listen-model.
    /// Key: SCUBADIVE_LISTEN_KEY.
    #[arg(long, env = "SCUBADIVE_LISTEN_URL", conflicts_with = "whisper_model")]
    listen_url: Option<String>,
    #[arg(long, env = "SCUBADIVE_LISTEN_MODEL")]
    listen_model: Option<String>,
}

impl Hearing {
    fn transcriber(&self) -> Result<Transcriber> {
        let transcriber = match (&self.whisper_model, &self.listen_url) {
            (Some(model), _) => Transcriber::Local {
                model: model.clone(),
            },
            (None, Some(url)) => {
                eprintln!("Recordings are sent to the transcription service.");
                let model = self.listen_model.clone();
                Transcriber::Service {
                    url: url.clone(),
                    key: key("SCUBADIVE_LISTEN_KEY"),
                    model: model.context("--listen-url needs --listen-model")?,
                }
            }
            (None, None) => bail!("listening needs --whisper-model or --listen-url"),
        };
        transcriber.check()?;
        Ok(transcriber)
    }
}

type SharedOverlay = Option<Rc<RefCell<Overlay>>>;

fn open_overlay(hidden: bool, area: Result<Area>) -> SharedOverlay {
    if hidden {
        return None;
    }
    area.and_then(Overlay::start)
        .inspect_err(|e| eprintln!("No overlay: {e:#}."))
        .ok()
        .map(|overlay| Rc::new(RefCell::new(overlay)))
}

fn show_on(overlay: &SharedOverlay) -> Box<dyn FnMut(Option<Voice>)> {
    let overlay = overlay.clone();
    Box::new(move |voice| {
        if let Some(overlay) = &overlay {
            overlay.borrow_mut().voice(voice);
        }
    })
}

#[derive(Args)]
struct Speech {
    /// Voice name. Default: the system voice.
    #[arg(long, env = "SCUBADIVE_VOICE")]
    voice: Option<String>,
    /// OpenAI-compatible speech service. Needs --speech-model and --voice.
    /// Key: SCUBADIVE_SPEECH_KEY.
    #[arg(long, env = "SCUBADIVE_SPEECH_URL")]
    speech_url: Option<String>,
    #[arg(long, env = "SCUBADIVE_SPEECH_MODEL")]
    speech_model: Option<String>,
}

impl Speech {
    fn engine(&self) -> Result<Box<dyn Engine>> {
        Ok(match &self.speech_url {
            None => Box::new(SystemVoice::new(self.voice.clone())?),
            Some(url) => {
                let model = self.speech_model.as_deref();
                let model = model.context("--speech-url needs --speech-model")?;
                let voice = self.voice.as_deref();
                let voice = voice.context("--speech-url needs --voice")?;
                let key = key("SCUBADIVE_SPEECH_KEY");
                eprintln!("The voice is AI-generated. Spoken text is sent to the speech service.");
                Box::new(SpeechService::new(url, key, model, voice)?)
            }
        })
    }
}

fn connect(
    run: &Run,
    model: Option<&str>,
    system: &str,
    tools: &[Tool],
) -> Result<Box<dyn Provider>> {
    let (url, key_var) = run.provider.preset();
    let url = run.base_url.as_deref().or(url);
    let effort = run.effort.as_deref();
    if let Service::Anthropic = run.provider {
        ensure!(
            !run.text_actions,
            "Claude has tool use, so drop --text-actions"
        );
        let model = model.unwrap_or(provider::DEFAULT_MODEL);
        provider::credential()?;
        let fallback = !run.no_fallback;
        let url = url.unwrap_or(provider::DEFAULT_URL);
        let claude = Anthropic::new(url, model, effort, fallback, run.fast, system, tools)?;
        return Ok(Box::new(claude));
    }
    ensure!(!run.fast, "--fast works only with --provider anthropic");
    let harness = Service::HARNESSES.contains(&run.provider);
    ensure!(
        harness != url.is_some(),
        "set --base-url for custom, and not for claude-code or codex"
    );
    if let Service::ClaudeCode = run.provider {
        return Ok(Box::new(ClaudeCode::new(model, effort, system, tools)?));
    }
    let model = match model {
        None if harness => "",
        model => model.context("--model is required for this provider; pick one with vision")?,
    };
    let key = key_var.and_then(key);
    if let (None, Some(var), false) = (&key, key_var, matches!(run.provider, Service::Custom)) {
        bail!("save a key with `scubadive key`, or set {var}");
    }
    Ok(Box::new(OpenAi::new(
        url,
        key,
        model,
        effort,
        system,
        tools,
        run.text_actions || harness,
    )?))
}

/// Keeps the display on until this process ends.
#[cfg(target_os = "macos")]
fn stay_awake() -> Result<()> {
    std::process::Command::new("/usr/bin/caffeinate")
        .args(["-di", "-w", &std::process::id().to_string()])
        .spawn()
        .context("could not keep the display on")?;
    Ok(())
}

const SETTLE: Duration = Duration::from_millis(600);
const REFOCUS: Duration = Duration::from_secs(10);

fn serve(desk: &Desk, approvals: Approvals) -> Result<bool> {
    let stop = Stop::on_ctrl_c()?;
    let mut desktop = desk.open(None)?;
    let mut overlay = desk.overlay();
    let elements = !desk.no_elements;
    desk.announce("the connected MCP client");
    warn(&stop, approvals == Approvals::Auto && !desk.dry_run, false);
    let mut agent = Agent {
        desktop: desktop.as_mut(),
        provider: &mut Scripted::new(vec![]),
        person: &mut LocalPerson {
            stop: stop.clone(),
            chat: false,
            speaker: None,
            ears: None,
        },
        stop,
        options: Options {
            approvals,
            coordinates: Coordinates::Pixels,
            elements,
            max_turns: 0,
            settle: SETTLE,
            refocus: REFOCUS,
            guide: false,
            chat: false,
        },
        log: desk.log()?,
        narrate: None,
        stage: overlay.as_mut().map(|o| o as &mut dyn Stage),
        video: None,
    };
    let tools = mcp::tools(elements);
    mcp::serve(&mut agent, &tools, io::stdin().lock(), io::stdout())?;
    Ok(true)
}

fn run(mut run: Run) -> Result<bool> {
    let demo = matches!(run.provider, Service::Demo);
    if demo {
        run.desk.dry_run = true;
    }
    if run.show_me {
        ensure!(
            stop::key_state_available(),
            "--show-me cannot see clicks and keys here"
        );
        run.approve = Approvals::Auto;
    }
    if let Some(task) = &mut run.task {
        ensure!(!task.trim().is_empty(), "the task is empty");
        *task = notes::expand(&notes::folder()?, task)?;
    }
    ensure!(
        run.task.is_some() || run.listen || demo,
        "give a task or use --listen"
    );
    let speaker = match run.speak {
        Speak::Off => None,
        _ => Some(Speaker::new(run.speech.engine()?)),
    };
    let transcriber = match run.listen {
        true => Some(run.hearing.transcriber()?),
        false => None,
    };
    let stop = Stop::on_ctrl_c()?;
    let mut pipe = run.piped.then(|| Pipe::open(stop.clone()));
    let mut desktop = run.desk.open(run.show_me.then_some(&stop))?;
    let log = run.desk.log()?;
    let mut overlay = run.desk.overlay();
    ensure!(
        !run.show_me || overlay.is_some(),
        "--show-me needs the overlay"
    );
    let mut microphone = transcriber.map(|transcriber| Microphone {
        transcriber,
        show: show_on(&overlay),
    });
    let task = match (&run.task, &mut microphone) {
        (Some(task), _) => task.clone(),
        (None, Some(microphone)) => {
            eprintln!("Say what to do.");
            let Some(task) = microphone.listen(&stop)? else {
                bail!("heard no task");
            };
            eprintln!("Heard: {}", clean(&task, 2000));
            if confirm_task(&task) != Decision::Allow {
                println!("Not started.");
                return Ok(false);
            }
            task
        }
        (None, None) => String::new(),
    };
    let steps = match demo {
        true => Some(instant::demo()),
        false if run.show_me || run.chat => None,
        false => instant::parse(&task),
    };
    let simple = steps.is_some();
    let coordinates = match (run.coordinates, run.provider) {
        _ if simple => Coordinates::Norm1000,
        (Some(chosen), _) => chosen,
        (None, Service::Gemini) => Coordinates::Norm1000,
        (None, _) => Coordinates::Pixels,
    };
    let elements = !run.desk.no_elements;
    let mut task = task;
    let mut provider: Box<dyn Provider> = match steps {
        Some(steps) => {
            run.approve = Approvals::Auto;
            eprintln!("No model is needed, so nothing is sent.");
            Box::new(Scripted::new(steps))
        }
        None => {
            let app = run.desk.app.as_deref();
            let (video, guide) = (run.video.is_some(), run.show_me);
            let system = agent::system_prompt(coordinates, elements, video, guide, app);
            let tools = action::tools(elements, guide);
            let provider = connect(&run, run.model.as_deref(), &system, &tools)?;
            let notes = notes::read(&notes::file()?)?;
            if !notes.is_empty() {
                eprintln!("Your notes are sent to the model service.");
            }
            task = notes::with_task(&task, &notes);
            run.desk.announce("the model service");
            provider
        }
    };
    let unchecked = run.approve == Approvals::Auto && !simple && !run.desk.dry_run && !run.show_me;
    warn(&stop, unchecked, run.piped);
    if !run.piped {
        eprintln!("Starting in {} s.", run.delay);
    }
    #[cfg(target_os = "macos")]
    if run.afk {
        stay_awake()?;
    }
    stop.sleep(Duration::from_secs(run.delay));

    let video = run
        .video
        .map(|fps| Recorder::start(fps, move || desktop::camera(run.desk.monitor)));
    let connect_reviewer = || {
        let model = run.review_model.as_deref().or(run.model.as_deref());
        let system = review::system_prompt(coordinates);
        connect(&run, model, &system, &review::tools())
    };
    let mut reviewer = Reviewer {
        task: task.clone(),
        stop: stop.clone(),
        connect: &connect_reviewer,
    };
    let mut user = LocalPerson {
        stop: stop.clone(),
        chat: run.chat,
        speaker: speaker.as_ref(),
        ears: microphone.as_mut().map(|m| m as &mut dyn Ears),
    };
    let person: &mut dyn Person = match &mut pipe {
        _ if run.afk => &mut reviewer,
        Some(pipe) => pipe,
        None => &mut user,
    };
    let narrate = |text: &str| {
        if let (Speak::All, Some(speaker)) = (run.speak, &speaker) {
            speaker.narrate(text);
        }
    };
    let mut piped = PipeStage(overlay.clone());
    let stage = match run.piped {
        true => Some(&mut piped as &mut dyn Stage),
        false => overlay.as_mut().map(|o| o as &mut dyn Stage),
    };
    let outcome = Agent {
        desktop: desktop.as_mut(),
        provider: provider.as_mut(),
        person,
        stop: stop.clone(),
        options: Options {
            approvals: run.approve,
            coordinates,
            elements,
            max_turns: run.max_turns,
            settle: SETTLE,
            refocus: REFOCUS,
            guide: run.show_me,
            chat: run.chat,
        },
        log,
        narrate: Some(&narrate),
        stage,
        video: video.as_ref(),
    }
    .run(&task);
    drop((overlay, piped, microphone));
    if let (Err(_), Some(speaker)) = (&outcome, &speaker) {
        speaker.announce("The task ended early because of an error.");
        speaker.finish(&stop);
    }
    Ok(match outcome? {
        Outcome::Finished { success, summary } => {
            let label = if success { "Finished" } else { "Not finished" };
            let summary = clean(&summary, 4000);
            match run.piped {
                true => tell(&Told::Done {
                    success,
                    summary: summary.clone(),
                }),
                false => println!("{label}: {summary}"),
            }
            if let Some(speaker) = &speaker {
                speaker.announce(&format!("{label}. {summary}"));
                speaker.finish(&stop);
            }
            success
        }
        Outcome::Stopped => {
            println!("Stopped.");
            false
        }
    })
}

fn store_key(service: Service) -> Result<bool> {
    let var = service.preset().1.context("this provider needs no key")?;
    let key = rpassword::prompt_password(format!("{var}: "))?;
    save_key(var, &key)?;
    let empty = key.trim().is_empty();
    println!("{}", if empty { "Removed." } else { "Saved." });
    Ok(true)
}

fn save(name: Option<&str>, task: Option<&str>) -> Result<bool> {
    let folder = notes::folder()?;
    if let (Some(name), Some(task)) = (name, task) {
        ensure!(!task.trim().is_empty(), "the task is empty");
        notes::save_routine(&folder, name, task)?;
    }
    for name in notes::routines(&folder) {
        println!("@{name}: {}", notes::expand(&folder, &format!("@{name}"))?);
    }
    Ok(true)
}

fn remember(note: Option<&str>, app: Option<&str>) -> Result<bool> {
    let file = notes::file()?;
    if let Some(note) = note {
        ensure!(!note.trim().is_empty(), "the note is empty");
        match app {
            Some(app) => notes::add(&file, &format!("In {app}: {}", note.trim())),
            None => notes::add(&file, note),
        }?;
    }
    println!("{}\n\nEdit: {}", notes::read(&file)?, file.display());
    Ok(true)
}

fn say(text: &str, speech: &Speech) -> Result<bool> {
    let stop = Stop::on_ctrl_c()?;
    speech.engine()?.speak(&speakable(text), &stop)?;
    Ok(!stop.requested())
}

fn listen(hearing: &Hearing) -> Result<bool> {
    let stop = Stop::on_ctrl_c()?;
    let transcriber = hearing.transcriber()?;
    let show = show_on(&open_overlay(false, desktop::monitor_area(None)));
    let heard = Microphone { transcriber, show }.listen(&stop)?;
    println!("{}", clean(heard.as_deref().unwrap_or("(nothing)"), 4000));
    Ok(heard.is_some())
}

fn dictate(hearing: &Hearing, key: Keycode, no_overlay: bool) -> Result<bool> {
    let transcriber = hearing.transcriber()?;
    let stop = Stop::on_ctrl_c()?;
    let overlay = open_overlay(no_overlay, desktop::monitor_area(None));
    eprintln!("Hold {key} to talk, or double-tap it for hands-free. Ctrl-C here quits.");
    Dictation {
        transcriber: Some(&transcriber),
        key,
        show: &mut show_on(&overlay),
        tapped: &mut || {},
        deliver: &mut dictate::type_out,
        stop: &stop,
    }
    .run()?;
    Ok(true)
}

fn list_elements(delay: u64) -> Result<bool> {
    std::thread::sleep(Duration::from_secs(delay));
    let mut desktop = NativeDesktop::new(None, Detail::Standard, true)?;
    let elements = desktop.elements();
    let shot = desktop.look()?;
    let list = scubadive::elements::list(&elements, &shot, Coordinates::Pixels);
    println!("{}: {list}", desktop.focus().unwrap_or_default());
    Ok(!elements.is_empty())
}

fn doctor() -> bool {
    let ok = desktop::doctor();
    let mut ready = false;
    for service in Service::HARNESSES {
        let state = service.check();
        ready |= state.is_ok();
        match state {
            Ok(()) => println!("ok    {}: signed in", service.label()),
            Err(e) => println!("note  {}: {e:#}", service.label()),
        }
    }
    match provider::credential() {
        Ok(_) => println!("ok    Claude API: credentials found"),
        Err(_) if ready => {}
        Err(e) => println!("note  Claude API: {e:#}"),
    }
    for service in [Service::Openai, Service::Gemini, Service::Openrouter] {
        if service.preset().1.and_then(key).is_some() {
            println!("ok    {}: key found", service.label());
        }
    }
    ok
}

/// Adds folders that apps opened from Finder do not search, for `claude`, `codex`, `ant` and `whisper-cli`.
#[cfg(target_os = "macos")]
fn find_homebrew() {
    let path = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let path = format!("{path}:/opt/homebrew/bin:/usr/local/bin:{home}/.local/bin");
    // SAFETY: No other thread runs yet.
    unsafe { std::env::set_var("PATH", path) };
}

fn main() -> ExitCode {
    let command = Cli::parse().command.unwrap_or(Command::App);
    #[cfg(target_os = "macos")]
    if let Command::App = command {
        find_homebrew();
    }
    let result = match command {
        Command::App => app::run().map(|()| true),
        Command::Run(args) => run(*args),
        Command::Mcp { desk, approve } => serve(&desk, approve),
        Command::Key { service } => store_key(service),
        Command::Save { name, task } => save(name.as_deref(), task.as_deref()),
        Command::Remember { note, app } => remember(note.as_deref(), app.as_deref()),
        Command::Doctor => Ok(doctor()),
        Command::Say { text, speech } => say(&text, &speech),
        Command::Listen { hearing } => listen(&hearing),
        Command::Dictate {
            hearing,
            key,
            no_overlay,
        } => dictate(&hearing, key, no_overlay),
        Command::Elements { delay } => list_elements(delay),
        Command::Overlay { monitor } => overlay::run_window(&monitor).map(|()| true),
        Command::Screenshot {
            file,
            monitor,
            detail,
        } => NativeDesktop::new(monitor, detail, true)
            .and_then(|mut d| Ok(fs::write(&file, d.look()?.jpeg()?)?))
            .map(|()| true),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
