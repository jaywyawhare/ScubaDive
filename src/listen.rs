#[cfg(target_os = "macos")]
use crate::recognizer;
use crate::{http, overlay::Voice, speech::wav_file, stop::Stop};
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    FromSample, SampleFormat, SizedSample, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    path::PathBuf,
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

const RATE: u32 = 16_000;
const CHUNK: usize = RATE as usize / 50;

pub trait Ears {
    /// Records and transcribes one sentence.
    /// @param stop `&Stop` - ends the wait early
    /// @return `Result<Option<String>>` - the text, or none if nobody spoke
    fn listen(&mut self, stop: &Stop) -> Result<Option<String>>;
}

pub enum Transcriber {
    #[cfg(target_os = "macos")]
    System,
    Local {
        model: PathBuf,
    },
    Service {
        url: String,
        key: Option<String>,
        model: String,
    },
}

impl Transcriber {
    /// Returns the one that comes with the system, if any.
    /// @return `Option<Self>` - the transcriber
    pub fn built_in() -> Option<Self> {
        #[cfg(target_os = "macos")]
        return Some(Self::System);
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// Checks that the transcriber can run.
    /// @return `Result<()>` - an error that says what is missing
    pub fn check(&self) -> Result<()> {
        match self {
            #[cfg(target_os = "macos")]
            Self::System => recognizer::ready().map(|_| ()),
            Self::Local { model } => {
                ensure!(model.is_file(), "there is no file {}", model.display());
                let found = Command::new("whisper-cli").arg("--help").output();
                found.context("whisper-cli not found; install whisper.cpp")?;
                Ok(())
            }
            Self::Service { url, .. } => http::check_url(url),
        }
    }

    /// Transcribes mono 16 kHz samples.
    /// @param samples `&[f32]` - the sound
    /// @param stop `&Stop` - ends the wait early
    /// @return `Result<Option<String>>` - the text, or none without words
    pub fn transcribe(&self, samples: &[f32], stop: &Stop) -> Result<Option<String>> {
        let wav = wav(samples);
        let text = match self {
            #[cfg(target_os = "macos")]
            Self::System => recognizer::transcribe(&wav_file(&wav)?, stop)?,
            Self::Local { model } => {
                let path = wav_file(&wav)?;
                let output = Command::new("whisper-cli")
                    .args(["--no-timestamps", "--no-prints", "--language", "auto"])
                    .arg("--model")
                    .arg(model)
                    .arg("--file")
                    .arg(&path)
                    .output()
                    .context("whisper-cli not found; install whisper.cpp")?;
                ensure!(
                    output.status.success(),
                    "whisper-cli failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                String::from_utf8_lossy(&output.stdout).into_owned()
            }
            Self::Service { url, key, model } => {
                let url = http::endpoint(url, "audio/transcriptions")?;
                let headers = http::authorization(key.as_deref());
                let reply = http::post_form(&url, &headers, model, &wav, stop)?;
                let reply: serde_json::Value = serde_json::from_slice(&reply)
                    .context("the transcription service did not return JSON")?;
                let text = reply["text"].as_str();
                text.context("the transcription has no text")?.into()
            }
        };
        Ok(words(&text))
    }
}

/// Drops noise labels such as `[BLANK_AUDIO]` and `(music)`.
/// @param text `&str` - raw transcript
/// @return `Option<String>` - the text, or none without words
fn words(text: &str) -> Option<String> {
    let mut depth = 0;
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out.contains(char::is_alphanumeric).then_some(out)
}

pub struct Microphone {
    pub transcriber: Transcriber,
    pub show: Box<dyn FnMut(Option<Voice>)>,
}

pub(crate) enum Take {
    More,
    Keep,
    Drop,
}

impl Ears for Microphone {
    fn listen(&mut self, stop: &Stop) -> Result<Option<String>> {
        let heard = self.hear(stop);
        (self.show)(None);
        heard
    }
}

impl Microphone {
    /// Records until a pause, then transcribes.
    /// @param stop `&Stop` - ends the wait early
    /// @return `Result<Option<String>>` - the text, or none if nobody spoke
    fn hear(&mut self, stop: &Stop) -> Result<Option<String>> {
        eprintln!("Listening. Pause when you are done.");
        (self.show)(Some(Voice::listening(0.0, false)));
        let mut endpoint = Endpoint::default();
        let samples = record(|levels| {
            for level in levels {
                (self.show)(Some(Voice::listening(*level, false)));
                match endpoint.add(*level) {
                    Hearing::Waiting | Hearing::Speech => {}
                    Hearing::Finished => return Take::Keep,
                    Hearing::Nobody => return Take::Drop,
                }
            }
            if stop.requested() {
                Take::Drop
            } else {
                Take::More
            }
        })?;
        let Some(samples) = samples else {
            return Ok(None);
        };
        eprintln!("Transcribing.");
        (self.show)(Some(Voice::transcribing()));
        self.transcriber.transcribe(&samples, stop)
    }
}

/// Names the default microphone without opening it.
/// @return `Option<String>` - its name, if there is one
pub fn microphone() -> Option<String> {
    let device = cpal::default_host().default_input_device()?;
    Some(device.description().ok()?.name().to_owned())
}

type Sound = Result<(u32, Vec<f32>)>;

/// Opens the microphone and sends its sound.
/// @param tx `Sender<Sound>` - where the sound goes
/// @param closed `&Receiver<()>` - ends the recording when disconnected
/// @return `Result<()>` - an error if it cannot be used
fn capture(tx: Sender<Sound>, closed: &Receiver<()>) -> Result<()> {
    let device = cpal::default_host().default_input_device();
    let device = device.context("No microphone found")?;
    let supported = device
        .default_input_config()
        .context("Cannot use the microphone; check its permission for your terminal")?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let stream = match format {
        SampleFormat::F32 => open::<f32>(&device, config, tx),
        SampleFormat::I16 => open::<i16>(&device, config, tx),
        SampleFormat::I32 => open::<i32>(&device, config, tx),
        SampleFormat::U16 => open::<u16>(&device, config, tx),
        other => bail!("The microphone uses an unsupported format, {other}"),
    }?;
    stream.play()?;
    let _ = closed.recv();
    Ok(())
}

/// Records while a function wants more.
/// @param judge `impl FnMut(&[f32]) -> Take` - decides from the loudness of new chunks
/// @return `Result<Option<Vec<f32>>>` - the sound, or none if dropped
pub(crate) fn record(mut judge: impl FnMut(&[f32]) -> Take) -> Result<Option<Vec<f32>>> {
    let (tx, rx) = mpsc::channel();
    let (_open, closed) = mpsc::channel();
    thread::spawn(move || {
        if let Err(e) = capture(tx.clone(), &closed) {
            let _ = tx.send(Err(e));
        }
    });
    let mut resampler = None;
    let mut samples = Vec::new();
    let mut heard = 0;
    let mut last_data = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(sound) => {
                let (rate, chunk) = sound?;
                last_data = Instant::now();
                resampler
                    .get_or_insert_with(|| Resampler::new(rate))
                    .add(&chunk, &mut samples);
            }
            Err(RecvTimeoutError::Timeout) => {
                ensure!(
                    last_data.elapsed() < Duration::from_secs(5),
                    "The microphone sends no sound; check its permission for your terminal"
                );
            }
            Err(RecvTimeoutError::Disconnected) => bail!("The microphone stopped"),
        }
        let levels: Vec<_> = samples[heard..]
            .as_chunks::<CHUNK>()
            .0
            .iter()
            .map(|chunk| loudness(chunk))
            .collect();
        heard += levels.len() * CHUNK;
        match judge(&levels) {
            Take::More => {}
            Take::Keep => return Ok(Some(samples)),
            Take::Drop => return Ok(None),
        }
    }
}

/// Sends mono chunks from the audio thread.
/// @param device `&cpal::Device` - the microphone
/// @param config `StreamConfig` - its format
/// @param tx `Sender<Sound>` - where the sound goes
/// @return `Result<cpal::Stream>` - the stream
fn open<T>(device: &cpal::Device, config: StreamConfig, tx: Sender<Sound>) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono = data.chunks(channels).map(|frame| {
                frame.iter().map(|s| f32::from_sample_(*s)).sum::<f32>() / channels as f32
            });
            let _ = tx.send(Ok((config.sample_rate, mono.collect())));
        },
        |e| eprintln!("  microphone: {e}"),
        None,
    )?)
}

struct Resampler {
    step: f64,
    position: f64,
    sum: f32,
    count: u32,
    last: f32,
}

impl Resampler {
    /// Prepares a conversion to 16 kHz.
    /// @param rate `u32` - samples per second of the input
    /// @return `Self` - the converter
    fn new(rate: u32) -> Self {
        Self {
            step: f64::from(RATE) / f64::from(rate.max(1)),
            position: 0.0,
            sum: 0.0,
            count: 0,
            last: 0.0,
        }
    }

    /// Converts more sound.
    /// @param input `&[f32]` - new samples
    /// @param output `&mut Vec<f32>` - where the result is added
    fn add(&mut self, input: &[f32], output: &mut Vec<f32>) {
        for sample in input {
            self.sum += sample;
            self.count += 1;
            self.position += self.step;
            while self.position >= 1.0 {
                if self.count > 0 {
                    self.last = self.sum / self.count as f32;
                }
                output.push(self.last);
                (self.sum, self.count) = (0.0, 0);
                self.position -= 1.0;
            }
        }
    }
}

/// Measures the loudness of a chunk.
/// @param chunk `&[f32]` - the samples
/// @return `f32` - 0 to 1
fn loudness(chunk: &[f32]) -> f32 {
    (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len().max(1) as f32).sqrt()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Hearing {
    Waiting,
    Speech,
    Finished,
    Nobody,
}

pub(crate) struct Endpoint {
    noise: f32,
    chunks: u32,
    speech: u32,
    silence: u32,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            noise: 0.005,
            chunks: 0,
            speech: 0,
            silence: 0,
        }
    }
}

impl Endpoint {
    const PER_SECOND: u32 = 50;
    const PAUSE: u32 = Self::PER_SECOND * 3 / 2;
    const WAIT: u32 = Self::PER_SECOND * 10;
    const LONGEST: u32 = Self::PER_SECOND * 60;
    const SHORTEST: u32 = Self::PER_SECOND / 5;

    /// Tells whether enough speech was heard.
    /// @return `bool` - true if so
    pub(crate) fn speaking(&self) -> bool {
        self.speech >= Self::SHORTEST
    }

    /// Finds the end of speech.
    /// @param loudness `f32` - loudness of the next chunk
    /// @return `Hearing` - the state so far
    pub(crate) fn add(&mut self, loudness: f32) -> Hearing {
        self.chunks += 1;
        let loud = loudness > (self.noise * 3.0).max(0.01);
        self.noise = if loudness < self.noise {
            loudness
        } else {
            (self.noise * 1.002 + 0.000_001).min(0.05)
        };
        if loud {
            self.speech += 1;
            self.silence = 0;
        } else {
            self.silence += 1;
        }
        if self.speaking() {
            if self.silence >= Self::PAUSE || self.chunks >= Self::LONGEST {
                return Hearing::Finished;
            }
            return Hearing::Speech;
        }
        if self.silence >= Self::PAUSE {
            self.speech = 0;
        }
        if self.chunks >= Self::WAIT {
            return Hearing::Nobody;
        }
        Hearing::Waiting
    }
}

/// Builds a sound file.
/// @param samples `&[f32]` - mono 16 kHz samples
/// @return `Vec<u8>` - the WAV file
fn wav(samples: &[f32]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(size.to_le_bytes());
    for s in samples {
        out.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays chunks of sound.
    /// @param levels `&[(f32, u32)]` - loudness and number of chunks
    /// @return `Hearing` - the last state
    fn hear(levels: &[(f32, u32)]) -> Hearing {
        let mut endpoint = Endpoint::default();
        let mut last = Hearing::Waiting;
        for (level, chunks) in levels {
            for _ in 0..*chunks {
                last = endpoint.add(*level);
                if matches!(last, Hearing::Finished | Hearing::Nobody) {
                    return last;
                }
            }
        }
        last
    }

    #[test]
    fn finds_the_end_of_speech() {
        assert_eq!(
            hear(&[(0.002, 50), (0.1, 100), (0.002, 80)]),
            Hearing::Finished
        );
        assert_eq!(hear(&[(0.1, 50), (0.002, 40), (0.1, 50)]), Hearing::Speech);
        assert_eq!(hear(&[(0.002, 600)]), Hearing::Nobody);
        assert_eq!(
            hear(&[(0.002, 50), (0.5, 3), (0.002, 600)]),
            Hearing::Nobody
        );
        assert_eq!(hear(&[(0.1, 4000)]), Hearing::Finished);
    }

    #[test]
    fn resamples_to_the_expected_length() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let mut out = Vec::new();
            let mut resampler = Resampler::new(rate);
            for _ in 0..10 {
                resampler.add(&vec![0.5; rate as usize / 10], &mut out);
            }
            assert!(
                out.len().abs_diff(RATE as usize) <= 1,
                "{rate}: {}",
                out.len()
            );
            assert!(out.iter().all(|s| (s - 0.5).abs() < 0.001));
        }
    }

    #[test]
    fn ignores_descriptions_of_noise() {
        assert_eq!(words(" [BLANK_AUDIO]\n"), None);
        assert_eq!(words("(music) ..."), None);
        assert_eq!(words("\n Open  Notes. [noise]"), Some("Open Notes.".into()));
    }
}
