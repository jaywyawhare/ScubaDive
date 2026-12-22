use crate::{
    approval::clean,
    desktop,
    listen::{Endpoint, Take, Transcriber, record},
    overlay::Voice,
    stop::{Stop, key_state},
};
use anyhow::{Context, Result, bail, ensure};
use device_query::{DeviceQuery, Keycode};
use std::time::{Duration, Instant};

pub const DEFAULT_KEY: &str = if cfg!(target_os = "macos") {
    "ROption"
} else {
    "RControl"
};
const POLL: Duration = Duration::from_millis(15);
const TAP: Duration = Duration::from_millis(300);
const DOUBLE_TAP: Duration = Duration::from_millis(350);
const NOTICE: Duration = Duration::from_millis(1500);
const MAX_SPEECH: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, Default)]
struct Keys {
    talk: bool,
    other: bool,
    escape: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Start,
    Finish,
    Tap,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Idle,
    Held(Instant),
    Tapped(Instant),
    Locking,
    Locked,
    Unlocking,
    Ignored,
}

impl Gesture {
    /// Tells a hold, a double tap and a shortcut apart.
    /// @param keys `Keys` - what is held
    /// @param now `Instant` - the time
    /// @return `Option<Event>` - what just happened
    fn update(&mut self, keys: Keys, now: Instant) -> Option<Event> {
        let (next, event) = match *self {
            Self::Idle if keys.talk && keys.other => (Self::Ignored, None),
            Self::Idle if keys.talk => (Self::Held(now), Some(Event::Start)),
            Self::Held(_) | Self::Tapped(_) if keys.other => (Self::Ignored, Some(Event::Cancel)),
            Self::Held(since) if !keys.talk && now - since >= TAP => {
                (Self::Idle, Some(Event::Finish))
            }
            Self::Held(_) if !keys.talk => (Self::Tapped(now), None),
            Self::Tapped(_) if keys.talk => (Self::Locking, None),
            Self::Tapped(at) if now - at > DOUBLE_TAP => (Self::Idle, Some(Event::Tap)),
            Self::Locking | Self::Locked | Self::Unlocking if keys.escape => {
                (Self::Ignored, Some(Event::Cancel))
            }
            Self::Locking if !keys.talk => (Self::Locked, None),
            Self::Locked if keys.talk => (Self::Unlocking, None),
            Self::Unlocking if !keys.talk => (Self::Idle, Some(Event::Finish)),
            Self::Ignored if !keys.talk => (Self::Idle, None),
            same => (same, None),
        };
        *self = next;
        event
    }

    /// Tells whether recording goes on without the key.
    /// @return `bool` - true if it does
    fn hands_free(self) -> bool {
        matches!(self, Self::Locking | Self::Locked | Self::Unlocking)
    }
}

pub struct Dictation<'a> {
    pub transcriber: Option<&'a Transcriber>,
    pub key: Keycode,
    pub show: &'a mut dyn FnMut(Option<Voice>),
    pub tapped: &'a mut dyn FnMut(),
    pub deliver: &'a mut dyn FnMut(&str) -> Result<Option<&'static str>>,
    pub stop: &'a Stop,
}

impl Dictation<'_> {
    /// Delivers what is said while the key is held, until a stop is requested.
    /// @return `Result<()>` - an error if keys cannot be read
    pub fn run(&mut self) -> Result<()> {
        ensure!(
            !desktop::is_wayland(),
            "Wayland hides held keys from programs, so dictation does not work there"
        );
        let state = key_state()
            .context("cannot read held keys; allow your terminal under Accessibility")?;
        let key = self.key;
        let keys = || {
            let held = state.get_keys();
            Keys {
                talk: held.contains(&key),
                other: held.iter().any(|k| *k != key),
                escape: held.contains(&Keycode::Escape),
            }
        };
        let mut gesture = Gesture::Ignored;
        while !self.stop.requested() {
            self.stop.sleep(POLL);
            if gesture.update(keys(), Instant::now()) != Some(Event::Start) {
                continue;
            }
            match self.dictate_once(&keys, &mut gesture) {
                Ok(Some(done)) => self.notice("✅", done),
                Ok(None) => {}
                Err(e) => {
                    let why = format!("{e:#}");
                    eprintln!("{why}");
                    self.notice("⚠️", &clean(&why, 70));
                    gesture = Gesture::Ignored;
                }
            }
            (self.show)(None);
        }
        Ok(())
    }

    /// Shows a message for a moment.
    /// @param emoji `&str` - its icon
    /// @param text `&str` - the message
    fn notice(&mut self, emoji: &str, text: &str) {
        (self.show)(Some(Voice::new(emoji, text)));
        self.stop.sleep(NOTICE);
    }

    /// Records, transcribes and delivers once.
    /// @param keys `&dyn Fn() -> Keys` - reads what is held
    /// @param gesture `&mut Gesture` - the gesture so far, updated
    /// @return `Result<Option<&'static str>>` - what was done, or none if cancelled
    fn dictate_once(
        &mut self,
        keys: &dyn Fn() -> Keys,
        gesture: &mut Gesture,
    ) -> Result<Option<&'static str>> {
        let Some(transcriber) = self.transcriber else {
            loop {
                self.stop.sleep(POLL);
                match gesture.update(keys(), Instant::now()) {
                    Some(Event::Tap) => (self.tapped)(),
                    Some(Event::Finish) => bail!("Voice is not set up"),
                    None if !self.stop.requested() => continue,
                    _ => {}
                }
                return Ok(None);
            }
        };
        let start = Instant::now();
        let mut tapped = false;
        let mut endpoint = Endpoint::default();
        let mut spoke = false;
        (self.show)(Some(Voice::listening(0.0, false)));
        let samples = record(|levels| {
            for level in levels {
                endpoint.add(*level);
                spoke |= endpoint.speaking();
                (self.show)(Some(Voice::listening(*level, gesture.hands_free())));
            }
            match gesture.update(keys(), Instant::now()) {
                _ if self.stop.requested() => Take::Drop,
                Some(Event::Cancel) => Take::Drop,
                Some(Event::Tap) => {
                    tapped = true;
                    Take::Drop
                }
                Some(Event::Finish) => Take::Keep,
                _ if start.elapsed() > MAX_SPEECH => Take::Keep,
                _ => Take::More,
            }
        })?;
        if tapped {
            (self.tapped)();
        }
        let Some(samples) = samples else {
            return Ok(None);
        };
        ensure!(spoke, "Heard no speech");
        let focus = desktop::focus();
        (self.show)(Some(Voice::transcribing()));
        let text = transcriber.transcribe(&samples, self.stop)?;
        let text = clean(&text.context("Heard no words")?, usize::MAX);
        if desktop::focus() != focus {
            println!("{text}");
            bail!("Another app has focus. The text is in the terminal");
        }
        (self.deliver)(&text)
    }
}

/// Types the text into the focused app.
/// @param text `&str` - the text
/// @return `Result<Option<&'static str>>` - what was done
pub fn type_out(text: &str) -> Result<Option<&'static str>> {
    desktop::type_text(&format!("{text} "))?;
    Ok(Some("Typed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Keys = Keys {
        talk: false,
        other: false,
        escape: false,
    };
    const DOWN: Keys = Keys { talk: true, ..UP };

    /// Plays key changes.
    /// @param steps `&[(u64, Keys)]` - milliseconds and held keys
    /// @return `Vec<Event>` - the events
    fn events(steps: &[(u64, Keys)]) -> Vec<Event> {
        let start = Instant::now();
        let mut gesture = Gesture::Idle;
        steps
            .iter()
            .filter_map(|(ms, keys)| gesture.update(*keys, start + Duration::from_millis(*ms)))
            .collect()
    }

    #[test]
    fn holding_records_until_release() {
        let seen = events(&[(0, DOWN), (900, DOWN), (1000, UP), (1100, UP)]);
        assert_eq!(seen, [Event::Start, Event::Finish]);
    }

    #[test]
    fn double_tap_records_until_the_next_tap() {
        let on = [(0, DOWN), (100, UP), (200, DOWN), (300, UP), (9000, UP)];
        assert_eq!(events(&on), [Event::Start]);
        let off = [&on[..], &[(9100, DOWN), (9200, UP)]].concat();
        assert_eq!(events(&off), [Event::Start, Event::Finish]);
        let escape = Keys {
            escape: true,
            other: true,
            ..UP
        };
        let cancelled = [&on[..], &[(9100, escape), (9200, UP)]].concat();
        assert_eq!(events(&cancelled), [Event::Start, Event::Cancel]);
    }

    #[test]
    fn single_taps_and_shortcuts_type_nothing() {
        let tap = [(0, DOWN), (100, UP), (600, UP)];
        assert_eq!(events(&tap), [Event::Start, Event::Tap]);
        let shortcut = Keys {
            other: true,
            ..DOWN
        };
        let pressed = [(0, DOWN), (100, shortcut), (2000, DOWN), (2100, UP)];
        assert_eq!(events(&pressed), [Event::Start, Event::Cancel]);
        assert!(events(&[(0, shortcut), (900, DOWN), (1000, UP)]).is_empty());
    }
}
