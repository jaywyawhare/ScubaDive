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
use anyhow::Result;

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
