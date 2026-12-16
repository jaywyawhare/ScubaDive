use anyhow::{Context, Result};
use device_query::{DeviceQuery, DeviceState, Keycode};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const HOLD: Duration = Duration::from_millis(600);
const POLL: Duration = Duration::from_millis(40);

#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn trigger(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Sleeps until the time is up or a stop is requested.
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

    /// Watches for a held Escape key; returns false if it cannot.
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
                if keys.get_keys().contains(&Keycode::Escape) {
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

/// Counts clicks and keys so far, because a tap can be shorter than any poll.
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

#[cfg(not(target_os = "macos"))]
fn presses() -> u32 {
    0
}

/// Tells whether macOS lets this app control the computer; never opens a dialog.
#[cfg(target_os = "macos")]
pub fn trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        safe fn AXIsProcessTrusted() -> bool;
    }
    AXIsProcessTrusted()
}

#[cfg(not(target_os = "macos"))]
pub fn trusted() -> bool {
    true
}

/// Returns true once, so that the permission dialog opens only once.
pub fn may_ask() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    !ASKED.swap(true, Ordering::SeqCst)
}

/// Reads held keys and clicks, if this is allowed.
pub fn key_state() -> Option<DeviceState> {
    (trusted() || may_ask())
        .then(DeviceState::checked_new)
        .flatten()
}

/// Tells whether held keys can be read.
pub fn key_state_available() -> bool {
    !crate::desktop::is_wayland() && key_state().is_some()
}
