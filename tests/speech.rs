mod common;

use scubadive::{
    speech::{Engine, SpeechService},
    stop::Stop,
};
use std::{
    net::TcpListener,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Starts a pretend speech service.
/// @param audio `Vec<u8>` - its one reply
/// @return `(SpeechService, JoinHandle<String>)` - the engine and the request
fn serve(audio: Vec<u8>) -> (SpeechService, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (head, body) = common::answer(&listener, 200, &audio);
        head + &String::from_utf8(body).unwrap()
    });
    let service = SpeechService::new(&url, Some("k".into()), "some-model", "some-voice");
    (service.unwrap(), handle)
}

/// Builds silence with placeholder lengths.
/// @param seconds `usize` - its length
/// @return `Vec<u8>` - the WAV file
fn silence(seconds: usize) -> Vec<u8> {
    const RATE: u32 = 24_000;
    let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data\xff\xff\xff\xff");
    wav.resize(wav.len() + seconds * RATE as usize * 2, 0);
    wav
}

#[test]
fn sends_the_expected_request_and_rejects_other_replies() {
    let (mut service, server) = serve(b"{\"error\": \"no such voice\"}".to_vec());
    let error = service.speak("hello", &Stop::default()).unwrap_err();
    assert!(error.to_string().contains("did not return WAV"), "{error}");
    let request = server.join().unwrap();
    assert!(request.starts_with("post /v1/audio/speech "));
    assert!(request.contains("authorization: bearer k"));
    for part in [
        r#""input":"hello""#,
        r#""model":"some-model""#,
        r#""voice":"some-voice""#,
        r#""response_format":"wav""#,
    ] {
        assert!(request.contains(part), "{part}");
    }
}

#[test]
#[ignore = "plays a second of silence"]
fn plays_streamed_audio_to_the_end() {
    let (mut service, _server) = serve(silence(1));
    let start = Instant::now();
    service.speak("hello", &Stop::default()).unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[test]
#[ignore = "plays half a second of silence"]
fn playback_can_be_cut_off() {
    let (mut service, _server) = serve(silence(30));
    let cut = Stop::default();
    let trigger = cut.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        trigger.trigger();
    });
    let start = Instant::now();
    service.speak("hello", &cut).unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
#[ignore = "needs whisper.cpp and SCUBADIVE_TEST_SPEECH: raw 16 kHz mono 16-bit \"open the calendar\""]
fn recognizes_speech_locally() {
    use scubadive::listen::Transcriber;
    let model = std::env::var("SCUBADIVE_WHISPER_MODEL").unwrap().into();
    let raw = std::fs::read(std::env::var("SCUBADIVE_TEST_SPEECH").unwrap()).unwrap();
    let (samples, _) = raw.as_chunks::<2>();
    let samples = samples.iter();
    let samples = samples.map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0);
    let samples: Vec<_> = samples.collect();
    let transcriber = Transcriber::Local { model };
    transcriber.check().unwrap();
    let heard = transcriber.transcribe(&samples, &Stop::default()).unwrap();
    let heard = heard.expect("nothing recognized").to_lowercase();
    assert!(heard.contains("open the calendar"), "{heard}");
    let silence = transcriber.transcribe(&vec![0.0; 32_000], &Stop::default());
    eprintln!("speech: {heard:?}, silence: {:?}", silence.unwrap());
}
