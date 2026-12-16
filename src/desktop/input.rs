use crate::{
    action::{MainKey, Modifier, MouseButton, Point},
    stop::{may_ask, trusted},
};
use anyhow::{Context, Result};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};

#[derive(Debug, Clone, Copy)]
pub enum AnyKey {
    Modifier(Modifier),
    Main(MainKey),
}

pub trait Input {
    fn move_to(&mut self, p: Point) -> Result<()>;
    fn button(&mut self, button: MouseButton, down: bool) -> Result<()>;
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()>;
    fn key(&mut self, key: AnyKey, down: bool) -> Result<()>;
    fn text(&mut self, text: &str) -> Result<()>;
    /// Returns `None` where the OS does not tell.
    fn location(&mut self) -> Result<Option<Point>>;
}

pub struct EnigoInput {
    enigo: Enigo,
    scale: f64,
    notch: i32,
    knows_location: bool,
}

impl EnigoInput {
    pub fn new(prompt: bool) -> Result<Self> {
        let settings = Settings {
            open_prompt_to_get_permissions: prompt && !trusted() && may_ask(),
            ..Settings::default()
        };
        let enigo = Enigo::new(&settings).context(
            "cannot control the mouse and keyboard. On macOS, enable your terminal in System \
             Settings > Privacy & Security > Accessibility",
        )?;
        Ok(Self {
            enigo,
            scale: 1.0,
            notch: 1,
            knows_location: true,
        })
    }

    /// Opens a virtual pointer; `width` is the only monitor's, in logical coordinates.
    #[cfg(target_os = "linux")]
    pub fn wayland(width: f64) -> Result<Self> {
        const NO_XWAYLAND: &str = "none";
        let settings = Settings {
            x11_display: Some(NO_XWAYLAND.into()),
            ..Settings::default()
        };
        let mut enigo = Enigo::new(&settings)?;
        enigo.move_mouse(0, 0, Coordinate::Rel)?;
        let scale = f64::from(enigo.main_display()?.0) / width;
        Ok(Self {
            enigo,
            scale,
            notch: 15,
            knows_location: false,
        })
    }
}

fn direction(down: bool) -> Direction {
    if down {
        Direction::Press
    } else {
        Direction::Release
    }
}

impl Input for EnigoInput {
    fn move_to(&mut self, p: Point) -> Result<()> {
        let round = |v: f64| (v * self.scale).round() as i32;
        let (x, y) = (round(p.x), round(p.y));
        Ok(self.enigo.move_mouse(x, y, Coordinate::Abs)?)
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let button = match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
        };
        Ok(self.enigo.button(button, direction(down))?)
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        for (length, axis) in [(dx, Axis::Horizontal), (dy, Axis::Vertical)] {
            if length != 0 {
                self.enigo.scroll(length * self.notch, axis)?;
            }
        }
        Ok(())
    }

    fn key(&mut self, key: AnyKey, down: bool) -> Result<()> {
        Ok(self.enigo.key(enigo_key(key), direction(down))?)
    }

    fn text(&mut self, text: &str) -> Result<()> {
        Ok(self.enigo.text(text)?)
    }

    fn location(&mut self) -> Result<Option<Point>> {
        if !self.knows_location {
            return Ok(None);
        }
        let (x, y) = self.enigo.location()?;
        Ok(Some(Point {
            x: x.into(),
            y: y.into(),
        }))
    }
}

fn enigo_key(key: AnyKey) -> Key {
    const FUNCTION: [Key; 12] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
    ];
    match key {
        AnyKey::Modifier(Modifier::Ctrl) => Key::Control,
        AnyKey::Modifier(Modifier::Alt) => Key::Alt,
        AnyKey::Modifier(Modifier::Shift) => Key::Shift,
        AnyKey::Modifier(Modifier::Meta) => Key::Meta,
        AnyKey::Main(key) => match key {
            MainKey::Char(c) => Key::Unicode(c),
            MainKey::Function(n) => FUNCTION[usize::from(n) - 1],
            MainKey::Enter => Key::Return,
            MainKey::Tab => Key::Tab,
            MainKey::Escape => Key::Escape,
            MainKey::Space => Key::Space,
            MainKey::Backspace => Key::Backspace,
            MainKey::Delete => Key::Delete,
            MainKey::Home => Key::Home,
            MainKey::End => Key::End,
            MainKey::PageUp => Key::PageUp,
            MainKey::PageDown => Key::PageDown,
            MainKey::Up => Key::UpArrow,
            MainKey::Down => Key::DownArrow,
            MainKey::Left => Key::LeftArrow,
            MainKey::Right => Key::RightArrow,
        },
    }
}

#[cfg(target_os = "linux")]
pub struct KernelInput {
    sim: xa11y::InputSim,
    at: Point,
}

#[cfg(target_os = "linux")]
impl KernelInput {
    pub fn new() -> Result<Self> {
        Ok(Self {
            sim: xa11y::input_sim()?,
            at: Point { x: 0.0, y: 0.0 },
        })
    }
}

#[cfg(target_os = "linux")]
fn kernel_point(p: Point) -> Result<xa11y::input::Point> {
    Ok(xa11y::input::Point::try_from_f64(p.x, p.y)?)
}

#[cfg(target_os = "linux")]
impl Input for KernelInput {
    fn move_to(&mut self, p: Point) -> Result<()> {
        self.sim.backend().pointer_move(kernel_point(p)?)?;
        self.at = p;
        Ok(())
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let button = match button {
            MouseButton::Left => xa11y::input::MouseButton::Left,
            MouseButton::Right => xa11y::input::MouseButton::Right,
            MouseButton::Middle => xa11y::input::MouseButton::Middle,
        };
        let backend = self.sim.backend();
        let sent = if down {
            backend.pointer_down(button)
        } else {
            backend.pointer_up(button)
        };
        Ok(sent?)
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let delta = xa11y::input::ScrollDelta::new(dx, dy);
        let at = kernel_point(self.at)?;
        Ok(self.sim.backend().pointer_scroll(at, delta)?)
    }

    fn key(&mut self, key: AnyKey, down: bool) -> Result<()> {
        use xa11y::input::Key;
        let key = match key {
            AnyKey::Modifier(Modifier::Ctrl) => Key::Ctrl,
            AnyKey::Modifier(Modifier::Alt) => Key::Alt,
            AnyKey::Modifier(Modifier::Shift) => Key::Shift,
            AnyKey::Modifier(Modifier::Meta) => Key::Meta,
            AnyKey::Main(key) => match key {
                MainKey::Char(c) => Key::Char(c),
                MainKey::Function(n) => Key::F(n),
                MainKey::Enter => Key::Enter,
                MainKey::Tab => Key::Tab,
                MainKey::Escape => Key::Escape,
                MainKey::Space => Key::Space,
                MainKey::Backspace => Key::Backspace,
                MainKey::Delete => Key::Delete,
                MainKey::Home => Key::Home,
                MainKey::End => Key::End,
                MainKey::PageUp => Key::PageUp,
                MainKey::PageDown => Key::PageDown,
                MainKey::Up => Key::ArrowUp,
                MainKey::Down => Key::ArrowDown,
                MainKey::Left => Key::ArrowLeft,
                MainKey::Right => Key::ArrowRight,
            },
        };
        let backend = self.sim.backend();
        let sent = if down {
            backend.key_down(&key)
        } else {
            backend.key_up(&key)
        };
        Ok(sent?)
    }

    fn text(&mut self, text: &str) -> Result<()> {
        Ok(self.sim.backend().type_text(text)?)
    }

    fn location(&mut self) -> Result<Option<Point>> {
        Ok(None)
    }
}
