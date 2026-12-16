use super::{Desktop, native::focused_window};
use crate::{
    action::{Action, MouseButton, Point},
    elements::{self, Element, Placement},
    screen::{Area, Detail, Shot},
};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use xcap::Window;

/// One app's window, seen and used while other apps stay in front.
pub struct AppWindow {
    name: String,
    pid: u32,
    detail: Detail,
    elements: elements::Reader,
    field: Option<xa11y::Element>,
}

impl AppWindow {
    pub fn new(name: &str, detail: Detail) -> Result<Self> {
        ensure!(
            !super::is_wayland(),
            "Wayland does not show programs other windows, so --app does not work there"
        );
        let pid = windows()?
            .into_iter()
            .find(|w| w.app_name().is_ok_and(|n| n.eq_ignore_ascii_case(name)))
            .with_context(|| format!("no window of an app called {name:?}; open it first"))?
            .pid()?;
        Ok(Self {
            name: name.to_owned(),
            pid,
            detail,
            elements: elements::Reader::default(),
            field: None,
        })
    }

    /// Finds the app's frontmost window; a dialog comes before what it covers.
    fn window(&self) -> Result<Window> {
        windows()?
            .into_iter()
            .find(|w| w.pid().is_ok_and(|pid| pid == self.pid))
            .with_context(|| format!("{} has no open window", self.name))
    }

    fn area(&self) -> Result<Area> {
        let window = self.window()?;
        Ok(Area {
            x: window.x()?.into(),
            y: window.y()?.into(),
            width: window.width()?.into(),
            height: window.height()?.into(),
        })
    }

    fn at(&self, p: Point) -> Option<&(Element, xa11y::Element)> {
        let found = elements::at(self.elements.last.iter().map(|(e, _)| e), p)?;
        self.elements.last.iter().find(|(e, _)| e == found)
    }

    /// Presses a control through the accessibility API; returns false if it cannot.
    fn press(&mut self, at: Point) -> bool {
        self.elements();
        let Some((shown, control)) = self.at(at).cloned() else {
            return false;
        };
        let editable = matches!(
            shown.role.as_str(),
            "text_field" | "text_area" | "combo_box"
        );
        if editable && control.focus().is_ok() {
            self.field = Some(control);
            return true;
        }
        self.field = None;
        control.press().is_ok()
    }

    fn write(&mut self, text: &str) -> Result<()> {
        let plain = !text.contains(|c: char| c.is_control());
        if let Some(field) = &self.field
            && plain
            && field.type_text(text).is_ok()
        {
            return Ok(());
        }
        self.post(&Action::TypeText { text: text.into() })
    }

    #[cfg(target_os = "macos")]
    fn post(&self, action: &Action) -> Result<()> {
        post::to(self.pid, self.window()?.id()?, self.area()?, action)
    }

    #[cfg(not(target_os = "macos"))]
    fn post(&self, _: &Action) -> Result<()> {
        bail!("this is not possible in the background here; use a listed control")
    }
}

/// Captures the window, even where it is past the edge of the screen.
#[cfg(target_os = "macos")]
fn capture(window: &Window) -> Result<RgbaImage> {
    use core_graphics::{display::CGRectNull, window as list};
    // SAFETY: The constant is never written.
    let whole = unsafe { CGRectNull };
    let (option, framing) = (
        list::kCGWindowListOptionIncludingWindow,
        list::kCGWindowImageBoundsIgnoreFraming,
    );
    let image = list::create_image(whole, option, window.id()?, framing)
        .context("could not capture the window; allow screen recording")?;
    let (width, height) = (image.width(), image.height());
    let data = image.data();
    let rows = data.bytes().chunks_exact(image.bytes_per_row());
    let pixels = rows.flat_map(|row| row[..width * 4].as_chunks().0);
    let pixels = pixels.flat_map(|[b, g, r, a]| [*r, *g, *b, *a]).collect();
    RgbaImage::from_raw(width.try_into()?, height.try_into()?, pixels)
        .context("the captured window is incomplete")
}

#[cfg(not(target_os = "macos"))]
fn capture(window: &Window) -> Result<RgbaImage> {
    window
        .capture_image()
        .context("could not capture the window")
}

/// Lists ordinary windows from front to back.
fn windows() -> Result<Vec<Window>> {
    const SMALLEST: u32 = 60;
    let usable = |w: &Window| {
        !w.is_minimized().unwrap_or(true)
            && w.width().is_ok_and(|n| n >= SMALLEST)
            && w.height().is_ok_and(|n| n >= SMALLEST)
    };
    Ok(Window::all()?.into_iter().filter(usable).collect())
}

impl Desktop for AppWindow {
    fn look(&mut self) -> Result<Shot> {
        let area = self.area()?;
        Shot::new(capture(&self.window()?)?, area, self.detail)
    }

    fn focus(&mut self) -> Option<String> {
        Some(format!("{} ({})", self.name, self.pid))
    }

    fn pointer(&mut self) -> Result<Option<Point>> {
        Ok(None)
    }

    fn elements(&mut self) -> Vec<Element> {
        let Ok(area) = self.area() else {
            return vec![];
        };
        let placement = Placement {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
        };
        self.elements.read(Some(self.pid), area, Some(placement))
    }

    fn password_focused(&mut self) -> bool {
        self.elements();
        self.elements.password_focused
    }

    fn in_front(&mut self) -> bool {
        focused_window().is_some_and(|w| w.pid().is_ok_and(|pid| pid == self.pid))
    }

    fn perform(&mut self, action: &Action) -> Result<()> {
        match action {
            Action::Click {
                at,
                button: MouseButton::Left,
                count: 1,
            } if self.press(*at) => Ok(()),
            Action::TypeText { text } => self.write(text),
            Action::OpenApp { .. } => bail!("only {} may be used in this task", self.name),
            Action::MovePointer { .. } => bail!("the pointer belongs to the user in this task"),
            _ => self.post(action),
        }
    }
}

#[cfg(target_os = "macos")]
mod post {
    use crate::{
        action::{Action, Chord, Direction, MainKey, Modifier, MouseButton, Point},
        screen::Area,
    };
    use anyhow::{Context, Result, anyhow, bail};
    use core_graphics::{
        event::{
            CGEvent, CGEventField, CGEventFlags, CGEventRef, CGEventType, CGKeyCode, CGMouseButton,
            EventField, KeyCode, ScrollEventUnit,
        },
        event_source::{CGEventSource, CGEventSourceStateID},
        geometry::CGPoint,
    };
    use std::{ffi::c_char, thread::sleep, time::Duration};

    /// The field that AppKit reads an event's window from; it has no public name.
    const WINDOW_NUMBER: CGEventField = 51;

    /// Sends input to one process; the pointer and the focused app stay as they are.
    pub fn to(pid: u32, window: u32, area: Area, action: &Action) -> Result<()> {
        let pid = pid.try_into()?;
        let send = |event: CGEvent| {
            for field in [
                WINDOW_NUMBER,
                EventField::MOUSE_EVENT_WINDOW_UNDER_MOUSE_POINTER,
                EventField::MOUSE_EVENT_WINDOW_UNDER_MOUSE_POINTER_THAT_CAN_HANDLE_THIS_EVENT,
            ] {
                event.set_integer_value_field(field, window.into());
            }
            if let Some(p) = action.points().last() {
                place(&event, CGPoint::new(p.x - area.x, p.y - area.y))?;
            }
            event.post_to_pid(pid);
            sleep(Duration::from_millis(12));
            anyhow::Ok(())
        };
        match action {
            Action::Click { at, button, count } => {
                for n in 1..=*count {
                    for down in [true, false] {
                        send(mouse(*at, *button, down, n)?)?;
                    }
                }
            }
            Action::Scroll {
                at,
                direction,
                amount,
            } => {
                let (dx, dy) = match direction {
                    Direction::Up => (0, *amount),
                    Direction::Down => (0, -amount),
                    Direction::Left => (*amount, 0),
                    Direction::Right => (-amount, 0),
                };
                let event =
                    CGEvent::new_scroll_event(source()?, ScrollEventUnit::LINE, 2, dy, dx, 0);
                let event = event.map_err(|()| anyhow!("could not scroll"))?;
                event.set_location(CGPoint::new(at.x, at.y));
                send(event)?;
            }
            Action::TypeText { text } => {
                for c in text.replace("\r\n", "\n").chars() {
                    let code = match c {
                        '\n' | '\r' => KeyCode::RETURN,
                        '\t' => KeyCode::TAB,
                        _ => KeyCode::SPACE,
                    };
                    for down in [true, false] {
                        let event = key(code, down)?;
                        if !c.is_control() {
                            event.set_string(c.encode_utf8(&mut [0; 4]));
                        }
                        send(event)?;
                    }
                }
            }
            Action::PressKeys { keys } => {
                let chord = Chord::parse(keys)?;
                let main = chord.key.context("a modifier alone does nothing here")?;
                let flags = chord.modifiers.iter().map(|m| match m {
                    Modifier::Ctrl => CGEventFlags::CGEventFlagControl,
                    Modifier::Alt => CGEventFlags::CGEventFlagAlternate,
                    Modifier::Shift => CGEventFlags::CGEventFlagShift,
                    Modifier::Meta => CGEventFlags::CGEventFlagCommand,
                });
                let flags: CGEventFlags = flags.collect();
                for down in [true, false] {
                    let event = key(code(main)?, down)?;
                    event.set_flags(flags);
                    send(event)?;
                }
            }
            _ => bail!("this is not possible in the background"),
        }
        Ok(())
    }

    /// Sets where in its window an event happens, with a call that macOS has but does not document.
    fn place(event: &CGEvent, at: CGPoint) -> Result<()> {
        type Place = unsafe extern "C" fn(*const CGEventRef, CGPoint);
        const ANY_LIBRARY: isize = -2;
        unsafe extern "C" {
            fn dlsym(library: isize, name: *const c_char) -> Option<Place>;
        }
        // SAFETY: The signature matches CoreGraphics, and the event lives through the call.
        unsafe {
            let place = dlsym(ANY_LIBRARY, c"CGEventSetWindowLocation".as_ptr());
            let place = place.context("this macOS cannot click in the background")?;
            place(&raw const **event, at);
        }
        Ok(())
    }

    fn source() -> Result<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::Private)
            .map_err(|()| anyhow!("could not create an event"))
    }

    fn key(code: CGKeyCode, down: bool) -> Result<CGEvent> {
        CGEvent::new_keyboard_event(source()?, code, down)
            .map_err(|()| anyhow!("could not create a key event"))
    }

    fn mouse(at: Point, button: MouseButton, down: bool, count: u8) -> Result<CGEvent> {
        use CGEventType::*;
        let (kind, button) = match (button, down) {
            (MouseButton::Left, true) => (LeftMouseDown, CGMouseButton::Left),
            (MouseButton::Left, false) => (LeftMouseUp, CGMouseButton::Left),
            (MouseButton::Right, true) => (RightMouseDown, CGMouseButton::Right),
            (MouseButton::Right, false) => (RightMouseUp, CGMouseButton::Right),
            (MouseButton::Middle, true) => (OtherMouseDown, CGMouseButton::Center),
            (MouseButton::Middle, false) => (OtherMouseUp, CGMouseButton::Center),
        };
        let event = CGEvent::new_mouse_event(source()?, kind, CGPoint::new(at.x, at.y), button)
            .map_err(|()| anyhow!("could not create a click"))?;
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, count.into());
        Ok(event)
    }

    /// Finds a key on the US layout, which shortcuts of most layouts share.
    fn code(key: MainKey) -> Result<CGKeyCode> {
        const ROW: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`";
        const FUNCTION: [CGKeyCode; 12] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
        Ok(match key {
            MainKey::Char('+') => KeyCode::ANSI_EQUAL,
            MainKey::Char(c) => ROW
                .chars()
                .position(|k| k == c && k != '\0')
                .with_context(|| format!("no key for {c:?}"))?
                .try_into()?,
            MainKey::Function(n) => FUNCTION[usize::from(n) - 1],
            MainKey::Enter => KeyCode::RETURN,
            MainKey::Tab => KeyCode::TAB,
            MainKey::Escape => KeyCode::ESCAPE,
            MainKey::Space => KeyCode::SPACE,
            MainKey::Backspace => KeyCode::DELETE,
            MainKey::Delete => KeyCode::FORWARD_DELETE,
            MainKey::Home => KeyCode::HOME,
            MainKey::End => KeyCode::END,
            MainKey::PageUp => KeyCode::PAGE_UP,
            MainKey::PageDown => KeyCode::PAGE_DOWN,
            MainKey::Up => KeyCode::UP_ARROW,
            MainKey::Down => KeyCode::DOWN_ARROW,
            MainKey::Left => KeyCode::LEFT_ARROW,
            MainKey::Right => KeyCode::RIGHT_ARROW,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_key_codes() {
            for (c, expected) in [
                ('a', KeyCode::ANSI_A),
                ('v', KeyCode::ANSI_V),
                ('b', KeyCode::ANSI_B),
                ('0', KeyCode::ANSI_0),
                ('l', KeyCode::ANSI_L),
                ('m', KeyCode::ANSI_M),
                ('.', KeyCode::ANSI_PERIOD),
                ('`', KeyCode::ANSI_GRAVE),
            ] {
                assert_eq!(code(MainKey::Char(c)).unwrap(), expected, "{c}");
            }
            assert!(code(MainKey::Char('é')).is_err());
        }
    }
}
