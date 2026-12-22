mod app;
mod input;
mod native;

pub use app::AppWindow;
pub use native::{
    NativeDesktop, camera, doctor, focus, monitor_area, screen_permission, type_text,
};

use crate::{
    action::{Action, Point},
    elements::Element,
    screen::Shot,
    stop::Stop,
};
use anyhow::{Context, Result};

pub trait Desktop {
    /// Takes a screenshot.
    /// @return `Result<Shot>` - the screenshot
    fn look(&mut self) -> Result<Shot>;
    /// Names the app with keyboard focus.
    /// @return `Option<String>` - its name, if known
    fn focus(&mut self) -> Option<String>;
    /// Returns the place of the pointer.
    /// @return `Result<Option<Point>>` - OS coordinates, or none if the OS does not tell
    fn pointer(&mut self) -> Result<Option<Point>>;
    /// Lists controls in the focused app.
    /// @return `Vec<Element>` - the controls
    fn elements(&mut self) -> Vec<Element>;
    /// Tells whether a password field has focus.
    /// @return `bool` - true if one does
    fn password_focused(&mut self) -> bool {
        self.elements().iter().any(|e| e.focused && e.password)
    }
    /// Tells whether targets can be framed where the user sees them.
    /// @return `bool` - true if they can
    fn in_front(&mut self) -> bool {
        true
    }
    /// Performs an action in OS coordinates, leaving no key or button held.
    /// @param action `&Action` - the action, in OS coordinates
    /// @return `Result<()>` - an error if it failed, perhaps halfway
    fn perform(&mut self, action: &Action) -> Result<()>;
}

type Perform<D> = Box<dyn FnMut(&mut D, &Action) -> Result<()>>;

pub struct Instead<D> {
    desktop: D,
    perform: Perform<D>,
}

impl<D: Desktop> Instead<D> {
    /// Prints actions instead of performing them.
    /// @param desktop `D` - the real desktop
    /// @return `Self` - the replacement
    pub fn dry_run(desktop: D) -> Self {
        Self {
            desktop,
            perform: Box::new(|_, action| {
                eprintln!("  dry run, not performed: {}", action.describe());
                Ok(())
            }),
        }
    }

    /// Leaves everything but scrolling and pointing to the user.
    /// @param desktop `D` - the real desktop
    /// @param stop `Stop` - ends the wait for the user
    /// @return `Self` - the replacement
    pub fn the_user(desktop: D, stop: Stop) -> Self {
        Self {
            desktop,
            perform: Box::new(move |desktop, action| {
                if action.changes_state() {
                    stop.await_input()
                } else {
                    desktop.perform(action)
                }
            }),
        }
    }
}

impl<D: Desktop> Desktop for Instead<D> {
    fn look(&mut self) -> Result<Shot> {
        self.desktop.look()
    }
    fn focus(&mut self) -> Option<String> {
        self.desktop.focus()
    }
    fn pointer(&mut self) -> Result<Option<Point>> {
        self.desktop.pointer()
    }
    fn elements(&mut self) -> Vec<Element> {
        self.desktop.elements()
    }
    fn password_focused(&mut self) -> bool {
        self.desktop.password_focused()
    }
    fn in_front(&mut self) -> bool {
        self.desktop.in_front()
    }
    fn perform(&mut self, action: &Action) -> Result<()> {
        (self.perform)(&mut self.desktop, action)
    }
}

/// Tells whether this is a Wayland session.
/// @return `bool` - true if it is
pub fn is_wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub struct Awake {
    #[cfg(not(target_os = "windows"))]
    child: std::process::Child,
    #[cfg(target_os = "windows")]
    _held: std::sync::mpsc::Sender<()>,
}

/// Keeps the computer and its display awake until the result is dropped.
/// @return `Result<Awake>` - the hold
#[cfg(not(target_os = "windows"))]
pub fn stay_awake() -> Result<Awake> {
    let pid = std::process::id().to_string();
    let mut command = match cfg!(target_os = "macos") {
        true => std::process::Command::new("/usr/bin/caffeinate"),
        false => std::process::Command::new("systemd-inhibit"),
    };
    match cfg!(target_os = "macos") {
        true => command.args(["-di", "-w", &pid]),
        false => command
            .args([
                "--what=idle:sleep",
                "--who=ScubaDive",
                "--why=A task is running",
            ])
            .args(["tail", &format!("--pid={pid}"), "-f", "/dev/null"]),
    };
    let child = command.stdout(std::process::Stdio::null()).spawn();
    let child = child.context("could not keep the computer awake")?;
    Ok(Awake { child })
}

/// Keeps the computer and its display awake until the result is dropped.
/// @return `Result<Awake>` - the hold
#[cfg(target_os = "windows")]
pub fn stay_awake() -> Result<Awake> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn SetThreadExecutionState(flags: u32) -> u32;
    }
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM: u32 = 0x1;
    const DISPLAY: u32 = 0x2;
    let (held, released) = std::sync::mpsc::channel::<()>();
    let (started, set) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = started.send(SetThreadExecutionState(CONTINUOUS | SYSTEM | DISPLAY) != 0);
        let _ = released.recv();
        SetThreadExecutionState(CONTINUOUS);
    });
    let set = set.recv().ok().filter(|set| *set);
    set.map(|_| Awake { _held: held })
        .context("could not keep the computer awake")
}

#[cfg(not(target_os = "windows"))]
impl Drop for Awake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
