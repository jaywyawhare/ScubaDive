mod app;
mod input;
mod native;

pub use app::AppWindow;
pub use native::{NativeDesktop, camera, doctor, focus, monitor_area, type_text};

use crate::{
    action::{Action, Point},
    elements::Element,
    screen::Shot,
    stop::Stop,
};
use anyhow::Result;

pub trait Desktop {
    fn look(&mut self) -> Result<Shot>;
    /// Names the app with keyboard focus.
    fn focus(&mut self) -> Option<String>;
    /// Returns `None` where the OS does not tell.
    fn pointer(&mut self) -> Result<Option<Point>>;
    /// Lists controls in the focused app.
    fn elements(&mut self) -> Vec<Element>;
    /// Works even where controls cannot be listed.
    fn password_focused(&mut self) -> bool {
        self.elements().iter().any(|e| e.focused && e.password)
    }
    /// Tells whether targets can be framed where the user sees them.
    fn in_front(&mut self) -> bool {
        true
    }
    /// Performs an action in OS coordinates, leaving no key or button held.
    fn perform(&mut self, action: &Action) -> Result<()>;
}

type Perform<D> = Box<dyn FnMut(&mut D, &Action) -> Result<()>>;

/// Shows the real desktop but replaces how actions are performed.
pub struct Instead<D> {
    desktop: D,
    perform: Perform<D>,
}

impl<D: Desktop> Instead<D> {
    pub fn dry_run(desktop: D) -> Self {
        Self {
            desktop,
            perform: Box::new(|_, action| {
                eprintln!("  dry run, not performed: {}", action.describe());
                Ok(())
            }),
        }
    }

    /// Scrolls and moves the pointer, but leaves everything else to the user.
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

pub fn is_wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}
