use super::{
    Desktop,
    input::{AnyKey, EnigoInput, Input},
};
use crate::{
    action::{Action, Chord, Direction, MainKey, MouseButton, Point},
    elements::{self, Element, Placement},
    screen::{Area, Detail, Shot},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    thread::sleep,
    time::{Duration, Instant},
};
use xcap::{Monitor, Window};

pub struct NativeDesktop {
    input: Box<dyn Input>,
    elements: elements::Reader,
    monitor: Monitor,
    detail: Detail,
}

impl NativeDesktop {
    /// Opens a monitor and the input devices.
    /// @param monitor `Option<usize>` - its number, or none for the main one
    /// @param detail `Detail` - screenshot size
    /// @param prompt `bool` - may open the permission dialog
    /// @return `Result<Self>` - the desktop
    pub fn new(monitor: Option<usize>, detail: Detail, prompt: bool) -> Result<Self> {
        prepare();
        ensure!(
            screen_permission(),
            "screen recording is not allowed. Enable it for your terminal in System Settings > \
             Privacy & Security > Screen & System Audio Recording, then restart the terminal"
        );
        let count = Monitor::all().map_or(0, |m| m.len());
        let monitor = pick_monitor(monitor)?;
        Ok(Self {
            input: open_input(area(&monitor)?, count, prompt)?,
            elements: elements::Reader::default(),
            monitor,
            detail,
        })
    }

    /// Moves the pointer and checks that it arrived.
    /// @param p `Point` - OS coordinates
    /// @return `Result<()>` - an error if it did not arrive
    fn move_to(&mut self, p: Point) -> Result<()> {
        self.input.move_to(p)?;
        sleep(Duration::from_millis(60));
        if let Some(now) = self.input.location()? {
            ensure!(
                (now.x - p.x).hypot(now.y - p.y) <= 3.0,
                "the pointer did not reach the target, or someone moved it"
            );
        }
        Ok(())
    }

    /// Clicks once.
    /// @param button `MouseButton` - the button
    /// @return `Result<()>` - an error if it was not sent
    fn click(&mut self, button: MouseButton) -> Result<()> {
        let pressed = self.input.button(button, true);
        sleep(Duration::from_millis(30));
        let released = self.input.button(button, false);
        sleep(Duration::from_millis(40));
        pressed.and(released)
    }

    /// Drags with the left button.
    /// @param from `Point` - where to press
    /// @param to `Point` - where to release
    /// @return `Result<()>` - an error if it was not sent
    fn drag(&mut self, from: Point, to: Point) -> Result<()> {
        const STEPS: u32 = 20;
        self.move_to(from)?;
        self.input.button(MouseButton::Left, true)?;
        let moved = (0..=STEPS).try_for_each(|i| {
            let t = f64::from(i) / f64::from(STEPS);
            self.move_to(Point {
                x: from.x + (to.x - from.x) * t,
                y: from.y + (to.y - from.y) * t,
            })
        });
        let released = self.input.button(MouseButton::Left, false);
        moved.and(released)
    }

    /// Types text, with real Enter and Tab keys.
    /// @param text `&str` - the text
    /// @return `Result<()>` - an error if it was not typed
    fn write(&mut self, text: &str) -> Result<()> {
        for part in text
            .replace("\r\n", "\n")
            .split_inclusive(['\n', '\r', '\t'])
        {
            let words = part.trim_end_matches(['\n', '\r', '\t']);
            if !words.is_empty() {
                self.input.text(words)?;
            }
            let key = match &part[words.len()..] {
                "" => continue,
                "\t" => MainKey::Tab,
                _ => MainKey::Enter,
            };
            self.press(&Chord {
                modifiers: vec![],
                key: Some(key),
            })?;
        }
        Ok(())
    }

    /// Presses a shortcut and releases every key.
    /// @param chord `&Chord` - the shortcut
    /// @return `Result<()>` - an error if it was not sent
    fn press(&mut self, chord: &Chord) -> Result<()> {
        let modifiers = chord.modifiers.iter().map(|m| AnyKey::Modifier(*m));
        let mut held = Vec::new();
        let mut result = Ok(());
        for key in modifiers.chain(chord.key.map(AnyKey::Main)) {
            held.push(key);
            result = self.input.key(key, true);
            if result.is_err() {
                break;
            }
            sleep(Duration::from_millis(20));
        }
        for key in held.into_iter().rev() {
            result = result.and(self.input.key(key, false));
        }
        result
    }
}

impl Desktop for NativeDesktop {
    fn look(&mut self) -> Result<Shot> {
        let area = area(&self.monitor)?;
        let image = self
            .monitor
            .capture_image()
            .context("could not capture the screen")?;
        Shot::new(image, area, self.detail)
    }

    fn focus(&mut self) -> Option<String> {
        focus()
    }

    fn pointer(&mut self) -> Result<Option<Point>> {
        self.input.location()
    }

    fn elements(&mut self) -> Vec<Element> {
        let Ok(area) = area(&self.monitor) else {
            return vec![];
        };
        if super::is_wayland() {
            return self.elements.read(None, area, window_placement());
        }
        let scale = match scale(&self.monitor) {
            s if cfg!(target_os = "linux") && s.fract() < 0.05 => s,
            _ => 1.0,
        };
        let (x, y) = (0.0, 0.0);
        let pid = focused_window().and_then(|w| w.pid().ok());
        self.elements
            .read(pid, area, Some(Placement { x, y, scale }))
    }

    fn password_focused(&mut self) -> bool {
        self.elements();
        self.elements.password_focused
    }

    fn perform(&mut self, action: &Action) -> Result<()> {
        match action {
            Action::Click { at, button, count } => {
                self.move_to(*at)?;
                for _ in 0..*count {
                    self.click(*button)?;
                }
            }
            Action::MovePointer { to } => self.move_to(*to)?,
            Action::Drag { from, to } => self.drag(*from, *to)?,
            Action::Scroll {
                at,
                direction,
                amount,
            } => {
                self.move_to(*at)?;
                match direction {
                    Direction::Up => self.input.scroll(0, -amount)?,
                    Direction::Down => self.input.scroll(0, *amount)?,
                    Direction::Left => self.input.scroll(-amount, 0)?,
                    Direction::Right => self.input.scroll(*amount, 0)?,
                }
            }
            Action::TypeText { text } => self.write(text)?,
            Action::PressKeys { keys } => self.press(&Chord::parse(keys)?)?,
            Action::OpenApp { name } => open_app(name)?,
            Action::OpenUrl { url } => open_url(url)?,
            _ => bail!("`{}` is not a desktop action", action.describe()),
        }
        Ok(())
    }
}

/// Opens an app by name, never by path.
/// @param name `&str` - name of the app
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "macos")]
fn open_app(name: &str) -> Result<()> {
    run(std::process::Command::new("/usr/bin/open").args(["-a", name]))
}

/// Opens a checked web address in the default browser.
/// @param url `&str` - the address
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "macos")]
fn open_url(url: &str) -> Result<()> {
    run(std::process::Command::new("/usr/bin/open").arg(url))
}

/// Opens an app by name, never by path.
/// @param name `&str` - name of the app
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "windows")]
fn open_app(name: &str) -> Result<()> {
    const SCRIPT: &str = "$app = Get-StartApps | Where-Object Name -eq $env:SCUBADIVE_APP | \
        Select-Object -First 1; if (!$app) { throw 'no such app' }; \
        Start-Process ('shell:AppsFolder\\' + $app.AppID)";
    run(crate::speech::powershell(SCRIPT).env("SCUBADIVE_APP", name))
}

/// Opens a checked web address in the default browser.
/// @param url `&str` - the address
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "windows")]
fn open_url(url: &str) -> Result<()> {
    const SCRIPT: &str = "Start-Process $env:SCUBADIVE_URL";
    run(crate::speech::powershell(SCRIPT).env("SCUBADIVE_URL", url))
}

/// Opens an app by name, never by path.
/// @param name `&str` - name of the app
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "linux")]
fn open_app(name: &str) -> Result<()> {
    use std::env;
    let home = env::var("HOME").unwrap_or_default();
    let own = env::var("XDG_DATA_HOME").unwrap_or(format!("{home}/.local/share"));
    let shared = env::var("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    let entries: Vec<_> = std::iter::once(own.as_str())
        .chain(shared.split(':'))
        .filter_map(|folder| std::fs::read_dir(format!("{folder}/applications")).ok())
        .flat_map(Iterator::flatten)
        .filter_map(|file| launcher(&std::fs::read_to_string(file.path()).ok()?))
        .collect();
    let command = pick_app(&entries, name).with_context(|| format!("no app called {name:?}"))?;
    let (program, args) = command.split_first().context("that app has no command")?;
    start(program, args)
}

/// Opens a checked web address in the default browser.
/// @param url `&str` - the address
/// @return `Result<()>` - an error if it did not open
#[cfg(target_os = "linux")]
fn open_url(url: &str) -> Result<()> {
    start("xdg-open", &[url.to_owned()])
}

/// Starts a program without waiting for it.
/// @param program `&str` - its name
/// @param args `&[String]` - its arguments
/// @return `Result<()>` - an error if it did not start
#[cfg(target_os = "linux")]
fn start(program: &str, args: &[String]) -> Result<()> {
    use std::process::Stdio;
    std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not open it")?;
    Ok(())
}

/// Reads a desktop entry, unless it is hidden.
/// @param entry `&str` - text of the file
/// @return `Option<(String, Vec<String>)>` - the app's name and command
#[cfg(any(target_os = "linux", test))]
fn launcher(entry: &str) -> Option<(String, Vec<String>)> {
    let main = entry.split_once("[Desktop Entry]")?.1;
    let main = main.split("\n[").next()?;
    let value = |key: &str| {
        let mut pairs = main.lines().filter_map(|line| line.split_once('='));
        pairs.find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim())
    };
    if value("NoDisplay") == Some("true") || value("Hidden") == Some("true") {
        return None;
    }
    let words = value("Exec")?.split_whitespace();
    let words = words.filter(|word| !word.starts_with('%'));
    let words = words.map(|word| word.trim_matches('"').to_owned());
    Some((value("Name")?.to_lowercase(), words.collect()))
}

/// Finds an app by its name or the start of it.
/// @param entries `&'a [(String, Vec<String>)]` - names and commands
/// @param name `&str` - name to find
/// @return `Option<&'a [String]>` - its command
#[cfg(any(target_os = "linux", test))]
fn pick_app<'a>(entries: &'a [(String, Vec<String>)], name: &str) -> Option<&'a [String]> {
    let name = name.to_lowercase();
    let starts = format!("{name} ");
    let exact = entries.iter().find(|(n, _)| *n == name);
    let found = exact.or_else(|| entries.iter().find(|(n, _)| n.starts_with(&starts)));
    found.map(|(_, command)| command.as_slice())
}

/// Runs a command to its end.
/// @param command `&mut std::process::Command` - the command
/// @return `Result<()>` - an error with what it printed
#[cfg(not(target_os = "linux"))]
fn run(command: &mut std::process::Command) -> Result<()> {
    let output = command.output()?;
    let why = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "could not open it: {}", why.trim());
    Ok(())
}

/// Names the app with keyboard focus.
/// @return `Option<String>` - its name and process
pub fn focus() -> Option<String> {
    if super::is_wayland() {
        return elements::focused_app();
    }
    let window = focused_window()?;
    Some(format!(
        "{} ({})",
        window.app_name().ok()?,
        window.pid().ok()?
    ))
}

/// Types into the focused app; not for Wayland.
/// @param text `&str` - the text
/// @return `Result<()>` - an error if it was not typed
pub fn type_text(text: &str) -> Result<()> {
    EnigoInput::new(true)?.text(text)
}

/// Returns the place of a monitor.
/// @param monitor `Option<usize>` - its number, or none for the main one
/// @return `Result<Area>` - its area in OS coordinates
pub fn monitor_area(monitor: Option<usize>) -> Result<Area> {
    prepare();
    area(&pick_monitor(monitor)?)
}

/// Finds the window with focus.
/// @return `Option<Window>` - the window, if there is one
pub(super) fn focused_window() -> Option<Window> {
    let mut windows = Window::all().ok()?.into_iter();
    windows.find(|w| w.is_focused().unwrap_or(false))
}

/// Asks Sway where the focused window is.
/// @return `Option<Placement>` - its place, if Sway answers
fn window_placement() -> Option<Placement> {
    let output = std::process::Command::new("swaymsg")
        .args(["--raw", "--type", "get_tree"])
        .output()
        .ok()?;
    let tree = serde_json::from_slice(&output.stdout).ok()?;
    let window = focused_node(&tree)?;
    let at = |axis: &str| {
        let part = |name: &str| window[name][axis].as_f64().unwrap_or_default();
        part("rect") + part("window_rect") - part("geometry")
    };
    Some(Placement {
        x: at("x"),
        y: at("y"),
        scale: 1.0,
    })
}

/// Finds the focused window in Sway's tree.
/// @param node `&serde_json::Value` - part of the tree
/// @return `Option<&serde_json::Value>` - the window, if it is in there
fn focused_node(node: &serde_json::Value) -> Option<&serde_json::Value> {
    if node["focused"] == true && node["pid"].is_number() {
        return Some(node);
    }
    let children = ["nodes", "floating_nodes"].map(|kind| node[kind].as_array());
    children
        .into_iter()
        .flatten()
        .flatten()
        .find_map(focused_node)
}

/// Finds a monitor.
/// @param index `Option<usize>` - its number, or none for the main one
/// @return `Result<Monitor>` - the monitor
fn pick_monitor(index: Option<usize>) -> Result<Monitor> {
    let mut monitors = Monitor::all().context("could not list monitors")?;
    let index = match index {
        Some(i) => i,
        None => monitors
            .iter()
            .position(|m| m.is_primary().unwrap_or(false))
            .unwrap_or(0),
    };
    ensure!(
        index < monitors.len(),
        "monitor {index} not found; `scubadive doctor` lists them"
    );
    Ok(monitors.swap_remove(index))
}

/// Returns a function that captures the monitor.
/// @param monitor `Option<usize>` - its number, or none for the main one
/// @param detail `Detail` - size of each capture
/// @return `Result<impl FnMut() -> Result<Shot>>` - the function
pub fn camera(monitor: Option<usize>, detail: Detail) -> Result<impl FnMut() -> Result<Shot>> {
    prepare();
    let monitor = pick_monitor(monitor)?;
    let area = area(&monitor)?;
    Ok(move || Shot::new(monitor.capture_image()?, area, detail))
}

/// Opens the best input device for this session.
/// @param area `Area` - place of the monitor
/// @param monitors `usize` - how many there are
/// @param prompt `bool` - may open the permission dialog
/// @return `Result<Box<dyn Input>>` - the input
#[cfg(target_os = "linux")]
fn open_input(area: Area, monitors: usize, prompt: bool) -> Result<Box<dyn Input>> {
    if !super::is_wayland() {
        return Ok(Box::new(EnigoInput::new(prompt)?));
    }
    let first = match monitors {
        _ if std::env::var("SCUBADIVE_INPUT").is_ok_and(|v| v == "kernel") => {
            Err("turned off by SCUBADIVE_INPUT".into())
        }
        1 => EnigoInput::wayland(area.width).map_err(|e| format!("{e:#}")),
        n => Err(format!("it needs one monitor, not {n}")),
    };
    match first {
        Ok(input) => Ok(Box::new(input)),
        Err(first) => match super::input::KernelInput::new() {
            Ok(input) => Ok(Box::new(input)),
            Err(second) => bail!(
                "no way to send input in this Wayland session. Virtual pointer: {first}. Kernel \
                 device: {second}. For the latter, give your user access to /dev/uinput, usually \
                 by joining the `input` group"
            ),
        },
    }
}

/// Opens the best input device for this session.
/// @param _ `Area` - not used here
/// @param _ `usize` - not used here
/// @param prompt `bool` - may open the permission dialog
/// @return `Result<Box<dyn Input>>` - the input
#[cfg(not(target_os = "linux"))]
fn open_input(_: Area, _: usize, prompt: bool) -> Result<Box<dyn Input>> {
    Ok(Box::new(EnigoInput::new(prompt)?))
}

/// Returns the scale of a monitor.
/// @param monitor `&Monitor` - the monitor
/// @return `f64` - 1 if it states none
fn scale(monitor: &Monitor) -> f64 {
    match monitor.scale_factor() {
        Ok(s) if s > 0.0 => s.into(),
        _ => 1.0,
    }
}

/// Returns a monitor in points on macOS and Wayland, in pixels elsewhere.
/// @param monitor `&Monitor` - the monitor
/// @return `Result<Area>` - its area
fn area(monitor: &Monitor) -> Result<Area> {
    let scale = if cfg!(target_os = "linux") && !super::is_wayland() {
        scale(monitor)
    } else {
        1.0
    };
    Ok(Area {
        x: f64::from(monitor.x()?) * scale,
        y: f64::from(monitor.y()?) * scale,
        width: f64::from(monitor.width()?) * scale,
        height: f64::from(monitor.height()?) * scale,
    })
}

/// Makes Windows report unscaled coordinates.
fn prepare() {
    #[cfg(target_os = "windows")]
    let _ = enigo::set_dpi_awareness();
}

/// Tells whether the screen may be captured.
/// @return `bool` - true if it may
#[cfg(target_os = "macos")]
pub fn screen_permission() -> bool {
    core_graphics::access::ScreenCaptureAccess.preflight()
}

/// Tells whether the screen may be captured.
/// @return `bool` - true if it may
#[cfg(not(target_os = "macos"))]
pub fn screen_permission() -> bool {
    true
}

/// Prints what works here without moving or pressing anything.
/// @return `bool` - true if everything works
pub fn doctor() -> bool {
    prepare();
    let mut ok = true;
    let mut report = |name: &str, result: Result<String>| match result {
        Ok(text) => println!("ok    {name}: {text}"),
        Err(e) => {
            ok = false;
            println!("FAIL  {name}: {e:#}");
        }
    };
    match Monitor::all() {
        Ok(monitors) => {
            for (i, m) in monitors.iter().enumerate() {
                report(
                    &format!("monitor {i}"),
                    area(m).map(|a| {
                        let primary = m.is_primary().unwrap_or(false);
                        let note = if primary { ", primary" } else { "" };
                        format!("{}x{} at {},{}{note}", a.width, a.height, a.x, a.y)
                    }),
                );
            }
        }
        Err(e) => report("monitors", Err(e.into())),
    }
    match NativeDesktop::new(None, Detail::Standard, false) {
        Ok(mut desktop) => {
            report(
                "input",
                desktop.pointer().map(|p| match p {
                    Some(p) => format!("pointer at {}, {}", p.x, p.y),
                    None => "ready, but this session hides the pointer position, so moving it \
                                 will not pause the agent"
                        .into(),
                }),
            );
            let start = Instant::now();
            let shot = desktop.look();
            let taken = start.elapsed();
            report(
                "capture",
                shot.and_then(|s| {
                    let start = Instant::now();
                    let size = s.jpeg()?.len() / 1024;
                    Ok(format!(
                        "screenshot of {}x{} in {} ms, {size} KB JPEG in {} ms",
                        s.size().0,
                        s.size().1,
                        taken.as_millis(),
                        start.elapsed().as_millis()
                    ))
                }),
            );
            report(
                "focus",
                desktop
                    .focus()
                    .context("cannot tell which app has focus; that check will be skipped"),
            );
            let start = Instant::now();
            let controls = desktop.elements().len();
            let took = start.elapsed().as_millis();
            println!("note  accessibility: {controls} controls in the focused app in {took} ms");
        }
        Err(e) => report("capture and input", Err(e)),
    }
    match crate::listen::microphone() {
        Some(name) => println!("note  microphone: {name}"),
        None => println!("note  microphone: none found"),
    }
    if crate::stop::key_state_available() {
        report("stop key", Ok("hold Escape".into()));
    } else {
        report(
            "stop key",
            Err(anyhow::anyhow!("cannot read held keys; use Ctrl-C to stop")),
        );
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_linux_apps_by_name() {
        let entry = |name: &str, more: &str| {
            launcher(&format!(
                "[Desktop Entry]\nName={name}\nExec=/usr/bin/app \"--new\" %U\n{more}\n[Desktop Action x]\nName=Other\n"
            ))
        };
        let shown = [
            entry("Firefox Settings", ""),
            entry("Firefox", ""),
            entry("Disk Usage", ""),
        ];
        let entries: Vec<_> = shown.into_iter().flatten().collect();
        assert_eq!(
            pick_app(&entries, "firefox").unwrap(),
            ["/usr/bin/app", "--new"]
        );
        assert!(pick_app(&entries, "Disk").is_some());
        assert!(pick_app(&entries, "Fire").is_none());
        assert!(entry("Helper", "NoDisplay=true").is_none());
    }
}
