use crate::{approval::clean, http, stop::Stop};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    io::{ErrorKind, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_CHARS: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Speak {
    Off,
    /// Approvals, questions and the final summary.
    Important,
    /// Also each action that runs without approval.
    All,
}

pub trait Engine: Send {
    /// Returns when done, or soon after `cut` is triggered.
    fn speak(&mut self, text: &str, cut: &Stop) -> Result<()>;
}

#[derive(Default)]
struct State {
    next: Option<String>,
    cut: Stop,
    busy: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Speaker {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Speaker {
    pub fn new(mut engine: Box<dyn Engine>) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let worker = thread::spawn(move || {
            loop {
                let waiting = |s: &mut State| s.next.is_none() && !s.closed;
                let state = theirs.changed.wait_while(theirs.lock(), waiting);
                let mut state = state.unwrap_or_else(|e| e.into_inner());
                let Some(text) = state.next.take() else {
                    return;
                };
                state.cut = Stop::default();
                state.busy = true;
                let cut = state.cut.clone();
                drop(state);
                if let Err(e) = engine.speak(&text, &cut)
                    && !cut.requested()
                {
                    eprintln!("  could not speak: {e:#}");
                }
                theirs.lock().busy = false;
                theirs.changed.notify_all();
            }
        });
        Self {
            shared,
            worker: Some(worker),
        }
    }

    /// Speaks after the current line, replacing any waiting line.
    pub fn narrate(&self, text: &str) {
        let text = speakable(text);
        if !text.is_empty() {
            self.shared.lock().next = Some(text);
            self.shared.changed.notify_all();
        }
    }

    /// Cuts off the current line and speaks.
    pub fn announce(&self, text: &str) {
        self.hush();
        self.narrate(text);
    }

    pub fn hush(&self) {
        let mut state = self.shared.lock();
        state.next = None;
        state.cut.trigger();
    }

    /// Waits until everything is spoken, or silences it on a stop.
    pub fn finish(&self, stop: &Stop) {
        let end = Instant::now() + Duration::from_secs(90);
        let mut state = self.shared.lock();
        while state.busy || state.next.is_some() {
            if stop.requested() || Instant::now() > end {
                drop(state);
                return self.hush();
            }
            let wait = self
                .shared
                .changed
                .wait_timeout(state, Duration::from_millis(50));
            state = wait.unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.hush();
        self.shared.lock().closed = true;
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Removes brackets, which macOS voices read as commands.
pub fn speakable(text: &str) -> String {
    let text = clean(text, MAX_CHARS).replace(['[', ']'], " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct SystemVoice {
    voice: Option<String>,
}

impl SystemVoice {
    pub fn new(voice: Option<String>) -> Result<Self> {
        #[cfg(target_os = "macos")]
        if let Some(voice) = &voice {
            check_voice(voice)?;
        }
        Ok(Self { voice })
    }
}

/// Rejects unknown names, for which `say` would use the default voice.
#[cfg(target_os = "macos")]
fn check_voice(voice: &str) -> Result<()> {
    let output = Command::new("/usr/bin/say").args(["-v", "?"]).output()?;
    let list = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let voice = voice.to_lowercase();
    let found = list.lines().any(|line| {
        let before_sample = line.split('#').next().unwrap_or_default().trim_end();
        let name = before_sample
            .rsplit_once(' ')
            .map_or("", |(n, _)| n.trim_end());
        name == voice || name.starts_with(&format!("{voice} ("))
    });
    ensure!(
        found,
        "there is no voice `{voice}`; list them with `say -v '?'`"
    );
    Ok(())
}

impl Engine for SystemVoice {
    fn speak(&mut self, text: &str, cut: &Stop) -> Result<()> {
        run_first(system_commands(self.voice.as_deref(), text), text, cut)
    }
}

#[cfg(target_os = "macos")]
fn system_commands(voice: Option<&str>, _: &str) -> Vec<Command> {
    let mut say = Command::new("/usr/bin/say");
    say.args(voice.map(|v| format!("--voice={v}")))
        .args(["-f", "-"]);
    vec![say]
}

#[cfg(target_os = "windows")]
fn system_commands(voice: Option<&str>, text: &str) -> Vec<Command> {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; $isNotXml = 16; \
        $v = New-Object -ComObject SAPI.SpVoice; \
        if ($env:SCUBADIVE_VOICE) { \
            $m = @($v.GetVoices() | Where-Object { \
                $_.GetDescription().Contains($env:SCUBADIVE_VOICE) }); \
            if (!$m) { exit 1 }; $v.Voice = $m[0] }; \
        [void]$v.Speak($env:SCUBADIVE_TEXT, $isNotXml)";
    let mut sapi = powershell(SCRIPT);
    sapi.env("SCUBADIVE_VOICE", voice.unwrap_or_default())
        .env("SCUBADIVE_TEXT", text);
    vec![sapi]
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_commands(voice: Option<&str>, _: &str) -> Vec<Command> {
    ["espeak-ng", "espeak"]
        .map(|program| {
            let mut espeak = Command::new(program);
            espeak.arg("--stdin").args(voice.map(|v| format!("-v{v}")));
            espeak
        })
        .into()
}

#[cfg(target_os = "windows")]
pub(crate) fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    command
}

pub struct SpeechService {
    url: String,
    key: Option<String>,
    model: String,
    voice: String,
}

impl SpeechService {
    pub fn new(base_url: &str, key: Option<String>, model: &str, voice: &str) -> Result<Self> {
        Ok(Self {
            url: http::endpoint(base_url, "audio/speech")?,
            key,
            model: model.into(),
            voice: voice.into(),
        })
    }

    fn fetch(&self, text: &str, cut: &Stop) -> Result<Vec<u8>> {
        let body = json!({"model": self.model, "voice": self.voice,
                          "input": text, "response_format": "wav"});
        let headers = self.key.as_deref().map(http::bearer).into_iter().collect();
        let mut audio = http::post_bytes(&self.url, &headers, &body, cut)?;
        fix_wav(&mut audio)?;
        Ok(audio)
    }
}

impl Engine for SpeechService {
    fn speak(&mut self, text: &str, cut: &Stop) -> Result<()> {
        let audio = self.fetch(text, cut)?;
        let path = wav_file(&audio)?;
        run_first(players(&path), "", cut)
    }
}

#[cfg(target_os = "macos")]
fn players(path: &std::path::Path) -> Vec<Command> {
    let mut player = Command::new("/usr/bin/afplay");
    player.arg(path);
    vec![player]
}

#[cfg(target_os = "windows")]
fn players(path: &std::path::Path) -> Vec<Command> {
    let mut player = powershell(
        "$ErrorActionPreference = 'Stop'; \
         (New-Object System.Media.SoundPlayer $env:SCUBADIVE_AUDIO).PlaySync()",
    );
    player.env("SCUBADIVE_AUDIO", path);
    vec![player]
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn players(path: &std::path::Path) -> Vec<Command> {
    ["pw-play", "paplay", "aplay"]
        .map(|program| {
            let mut player = Command::new(program);
            player.arg(path);
            player
        })
        .into()
}

/// Writes a private file that is deleted when the returned path is dropped.
pub(crate) fn wav_file(audio: &[u8]) -> Result<tempfile::TempPath> {
    let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
    file.write_all(audio)?;
    Ok(file.into_temp_path())
}

/// Corrects the placeholder lengths that streaming services send.
fn fix_wav(audio: &mut [u8]) -> Result<()> {
    ensure!(
        audio.len() >= 12 && &audio[..4] == b"RIFF" && &audio[8..12] == b"WAVE",
        "the speech service did not return WAV audio"
    );
    let total = audio.len();
    let mut at = 12;
    while at + 8 <= total {
        let size = u32::from_le_bytes(audio[at + 4..at + 8].try_into()?) as usize;
        if &audio[at..at + 4] == b"data" {
            let real = total - at - 8;
            if size > real {
                audio[at + 4..at + 8].copy_from_slice(&u32::try_from(real)?.to_le_bytes());
                audio[4..8].copy_from_slice(&u32::try_from(total - 8)?.to_le_bytes());
            }
            return Ok(());
        }
        at = at.saturating_add(8 + size + size % 2);
    }
    bail!("the speech service returned WAV audio without sound")
}

/// Runs the first program that is installed.
fn run_first(commands: Vec<Command>, stdin: &str, cut: &Stop) -> Result<()> {
    let mut names = Vec::new();
    for mut command in commands {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match command.spawn() {
            Ok(child) => return run(child, stdin, cut),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                names.push(command.get_program().to_string_lossy().into_owned());
            }
            Err(e) => return Err(e).context("could not start the audio program"),
        }
    }
    bail!("install one of: {}", names.join(", "))
}

fn run(mut child: Child, stdin: &str, cut: &Stop) -> Result<()> {
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin.as_bytes());
    }
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "the audio program failed ({status}); check the voice name"
            );
            return Ok(());
        }
        if cut.requested() {
            let _ = child.kill();
            child.wait()?;
            return Ok(());
        }
        thread::sleep(Duration::from_millis(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    struct Fake {
        started: Sender<String>,
        go_on: Receiver<()>,
    }

    impl Engine for Fake {
        fn speak(&mut self, text: &str, cut: &Stop) -> Result<()> {
            self.started.send(text.into())?;
            while !cut.requested() && self.go_on.try_recv().is_err() {
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        }
    }

    fn fake() -> (Speaker, Receiver<String>, Sender<()>) {
        let (started, lines) = channel();
        let (next, go_on) = channel();
        (Speaker::new(Box::new(Fake { started, go_on })), lines, next)
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn stale_narration_is_dropped() {
        let (speaker, lines, next) = fake();
        speaker.narrate("one");
        assert_eq!(lines.recv_timeout(SOON).unwrap(), "one");
        speaker.narrate("two");
        speaker.narrate("three");
        next.send(()).unwrap();
        assert_eq!(lines.recv_timeout(SOON).unwrap(), "three");
    }

    #[test]
    fn announcements_interrupt_and_stop_silences() {
        let (speaker, lines, _next) = fake();
        speaker.narrate("long story");
        lines.recv_timeout(SOON).unwrap();
        speaker.announce("approve?");
        assert_eq!(lines.recv_timeout(SOON).unwrap(), "approve?");
        let stop = Stop::default();
        stop.trigger();
        speaker.finish(&stop);
        drop(speaker);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unknown_voices_are_rejected() {
        assert!(SystemVoice::new(Some("NoSuchVoiceX".into())).is_err());
        assert!(SystemVoice::new(None).is_ok());
        let list = Command::new("/usr/bin/say").args(["-v", "?"]).output();
        let list = String::from_utf8(list.unwrap().stdout).unwrap();
        if list.starts_with("Albert ") {
            assert!(SystemVoice::new(Some("albert".into())).is_ok());
        }
    }

    #[test]
    fn speech_commands_are_removed() {
        assert_eq!(
            speakable("hi [[slnc 99999]]\n there"),
            "hi slnc 99999 there"
        );
        assert_eq!(speakable(" \n"), "");
    }

    fn wav(size: u32) -> Vec<u8> {
        let mut w = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0".to_vec();
        w.extend([0; 16]);
        w.extend(b"data");
        w.extend(size.to_le_bytes());
        w.extend([0; 100]);
        w
    }

    #[test]
    fn repairs_streamed_wav_headers() {
        let mut audio = wav(u32::MAX);
        fix_wav(&mut audio).unwrap();
        assert_eq!(audio[40..44], 100u32.to_le_bytes());
        assert_eq!(audio[4..8], 136u32.to_le_bytes());
        let mut fine = wav(100);
        fix_wav(&mut fine).unwrap();
        assert_eq!(fine, wav(100));
        assert!(fix_wav(&mut b"{\"error\": \"not audio\"}".to_vec()).is_err());
        assert!(fix_wav(&mut wav(1)[..36].to_vec()).is_err());
    }
}
