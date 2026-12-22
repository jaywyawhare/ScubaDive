use anyhow::{Context, Result};
use device_query::{DeviceQuery, DeviceState, Keycode};
use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const HOLD: Duration = Duration::from_millis(600);
const POLL: Duration = Duration::from_millis(40);
static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static KEY_HELD: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    /// Requests a stop.
    pub fn trigger(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Tells whether a stop was requested.
    /// @return `bool` - true if it was
    pub fn requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Sleeps until the time is up or a stop is requested.
    /// @param total `Duration` - the time
    pub fn sleep(&self, total: Duration) {
        let end = Instant::now() + total;
        while !self.requested() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            thread::sleep(left.min(POLL));
        }
    }

    /// Returns a flag set by Ctrl-C; a second press exits.
    /// @return `Result<Self>` - the flag
    pub fn on_ctrl_c() -> Result<Self> {
        let flag = Self::default();
        let stop = flag.clone();
        ctrlc::set_handler(move || {
            if stop.requested() {
                std::process::exit(130);
            }
            eprintln!("\nStopping. Press Ctrl-C again to exit at once.");
            stop.trigger();
        })
        .context("could not install the Ctrl-C handler")?;
        Ok(flag)
    }

    /// Waits until the user has clicked or typed and then paused.
    /// @return `Result<()>` - an error if input cannot be seen
    pub fn await_input(&self) -> Result<()> {
        const PAUSE: Duration = Duration::from_millis(1200);
        const FAST_POLL: Duration = Duration::from_millis(8);
        let state = key_state().context("cannot see clicks and keys")?;
        let mut last: Option<Instant> = None;
        let mut count = presses();
        while !self.requested() && last.is_none_or(|t| t.elapsed() < PAUSE) {
            let clicking = state.get_mouse().button_pressed.contains(&true);
            let now = presses();
            if clicking || now != count || !state.get_keys().is_empty() {
                (last, count) = (Some(Instant::now()), now);
            }
            thread::sleep(FAST_POLL);
        }
        Ok(())
    }

    /// Stops when Escape is held, and notes when any key is held.
    /// @return `bool` - false if it cannot see the keys
    pub fn on_held_escape(&self) -> bool {
        if !key_state_available() {
            return false;
        }
        let stop = self.clone();
        thread::spawn(move || {
            let Some(keys) = key_state() else {
                return;
            };
            let mut since = None;
            while !stop.requested() {
                let held = keys.get_keys();
                if !held.is_empty() {
                    KEY_HELD.store(millis(Instant::now()), Ordering::SeqCst);
                }
                if held.contains(&Keycode::Escape) {
                    if since.get_or_insert_with(Instant::now).elapsed() >= HOLD {
                        eprintln!("\nEscape held: stopping.");
                        stop.trigger();
                    }
                } else {
                    since = None;
                }
                thread::sleep(POLL);
            }
        });
        true
    }
}

/// Tells whether a key was held after a moment, as far as `on_held_escape` saw.
/// @param since `Instant` - the moment
/// @return `bool` - true if one was
pub fn key_held_since(since: Instant) -> bool {
    KEY_HELD.load(Ordering::SeqCst) > millis(since)
}

/// Counts milliseconds from the first call.
/// @param at `Instant` - the moment
/// @return `u64` - milliseconds, at least 1
fn millis(at: Instant) -> u64 {
    let ms = at.saturating_duration_since(*START).as_millis();
    u64::try_from(ms).unwrap_or(u64::MAX).max(1)
}

/// Counts clicks and keys so far.
/// @return `u32` - the count, 0 where it is unknown
#[cfg(target_os = "macos")]
fn presses() -> u32 {
    const SESSION: i32 = 0;
    const LEFT_DOWN: u32 = 1;
    const RIGHT_DOWN: u32 = 3;
    const KEY_DOWN: u32 = 10;
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        safe fn CGEventSourceCounterForEventType(state: i32, event: u32) -> u32;
    }
    [LEFT_DOWN, RIGHT_DOWN, KEY_DOWN]
        .map(|event| CGEventSourceCounterForEventType(SESSION, event))
        .into_iter()
        .fold(0, u32::wrapping_add)
}

/// Counts clicks and keys so far.
/// @return `u32` - the count, 0 where it is unknown
#[cfg(not(target_os = "macos"))]
fn presses() -> u32 {
    0
}

/// Tells whether macOS lets this app control the computer.
/// @return `bool` - true if it does
#[cfg(target_os = "macos")]
pub fn trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        safe fn AXIsProcessTrusted() -> bool;
    }
    AXIsProcessTrusted()
}

/// Tells whether macOS lets this app control the computer.
/// @return `bool` - true if it does
#[cfg(not(target_os = "macos"))]
pub fn trusted() -> bool {
    true
}

/// Allows the permission dialog once.
/// @return `bool` - true the first time
pub fn may_ask() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    !ASKED.swap(true, Ordering::SeqCst)
}

/// Reads held keys and clicks, if this is allowed.
/// @return `Option<DeviceState>` - the reader
pub fn key_state() -> Option<DeviceState> {
    (trusted() || may_ask())
        .then(DeviceState::checked_new)
        .flatten()
}

/// Tells whether held keys can be read.
/// @return `bool` - true if they can
pub fn key_state_available() -> bool {
    !crate::desktop::is_wayland() && key_state().is_some()
}
