use crate::screen::{Area, Shot};
use anyhow::Result;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const KEEP: usize = 120;

#[derive(Debug, Clone)]
pub struct Frame {
    pub age: Duration,
    pub jpeg: Vec<u8>,
}

struct Kept {
    at: Instant,
    shot: Shot,
}

#[derive(Default)]
struct Film {
    kept: Vec<Kept>,
    last: Option<Shot>,
}

impl Film {
    /// Keeps a frame if something changed.
    /// @param shot `Shot` - the frame
    /// @param at `Instant` - when it was taken
    fn add(&mut self, shot: Shot, at: Instant) {
        if self.last.as_ref().is_some_and(|last| last.same(&shot)) {
            return;
        }
        if self.last.is_some() {
            if self.kept.len() == KEEP {
                let mut i = 0;
                self.kept.retain(|_| {
                    i += 1;
                    i % 2 == 0
                });
            }
            self.kept.push(Kept {
                at,
                shot: shot.clone(),
            });
        }
        self.last = Some(shot);
    }

    /// Empties the film into evenly spread frames.
    /// @param max `usize` - most frames
    /// @param hide `&[Area]` - areas to black out, in OS coordinates
    /// @return `Result<Vec<Frame>>` - the frames
    fn take(&mut self, max: usize, hide: &[Area]) -> Result<Vec<Frame>> {
        let kept = std::mem::take(&mut self.kept);
        let n = kept.len().min(max);
        (0..n)
            .map(|i| {
                let k = &kept[(i + 1) * kept.len() / n - 1];
                Ok(Frame {
                    age: k.at.elapsed(),
                    jpeg: k.shot.hidden(hide).jpeg()?,
                })
            })
            .collect()
    }
}

pub struct Recorder {
    film: Arc<Mutex<Film>>,
    end: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Records on a new thread.
    /// @param fps `u32` - frames per second
    /// @param open `impl FnOnce() -> Result<C> + Send + 'static` - opens the camera there
    /// @return `Self` - the recorder
    pub fn start<C>(fps: u32, open: impl FnOnce() -> Result<C> + Send + 'static) -> Self
    where
        C: FnMut() -> Result<Shot>,
    {
        let film = Arc::new(Mutex::new(Film::default()));
        let end = Arc::new(AtomicBool::new(false));
        let (theirs, ended) = (film.clone(), end.clone());
        let period = Duration::from_secs(1) / fps.max(1);
        let worker = thread::spawn(move || {
            let mut capture = match open() {
                Ok(c) => c,
                Err(e) => return eprintln!("  live video is off: {e:#}"),
            };
            while !ended.load(Ordering::SeqCst) {
                let start = Instant::now();
                if let Ok(shot) = capture() {
                    let mut film = theirs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    film.add(shot, start);
                }
                thread::sleep(period.saturating_sub(start.elapsed()));
            }
        });
        Self {
            film,
            end,
            worker: Some(worker),
        }
    }

    /// Returns what changed since the last call.
    /// @param max `usize` - most frames
    /// @param hide `&[Area]` - areas to black out, in OS coordinates
    /// @return `Result<Vec<Frame>>` - the frames
    pub fn take(&self, max: usize, hide: &[Area]) -> Result<Vec<Frame>> {
        self.film
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take(max, hide)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.end.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{Area, Detail};
    use image::{Rgba, RgbaImage};

    /// Builds a plain frame.
    /// @param color `u8` - its brightness
    /// @return `Shot` - the frame
    fn shot(color: u8) -> Shot {
        let raw = RgbaImage::from_pixel(64, 48, Rgba([color, color, color, 255]));
        let area = Area {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 48.0,
        };
        Shot::new(raw, area, Detail::Frame).unwrap()
    }

    #[test]
    fn keeps_only_changes_and_spreads_the_selection() {
        let mut film = Film::default();
        let now = Instant::now();
        for color in [0, 0, 0, 50, 50, 100, 150, 200, 200] {
            film.add(shot(color), now);
        }
        assert_eq!(film.kept.len(), 4);
        assert_eq!(film.take(2, &[]).unwrap().len(), 2);
        assert!(
            film.take(2, &[]).unwrap().is_empty(),
            "frames are sent once"
        );
        film.add(shot(200), now);
        assert!(film.take(2, &[]).unwrap().is_empty(), "still no change");
        film.add(shot(0), now);
        assert!(film.take(0, &[]).unwrap().is_empty());
    }

    #[test]
    fn stays_within_its_limit() {
        let mut film = Film::default();
        for i in 0..1000 {
            film.add(shot(if i % 2 == 0 { 0 } else { 200 }), Instant::now());
        }
        assert!(film.kept.len() <= KEEP);
    }

    #[test]
    fn records_on_its_own_thread() {
        let mut color = 0u8;
        let recorder = Recorder::start(200, move || {
            Ok(move || {
                color = color.wrapping_add(40);
                Ok(shot(color))
            })
        });
        thread::sleep(Duration::from_millis(100));
        assert!(!recorder.take(4, &[]).unwrap().is_empty());
    }
}
