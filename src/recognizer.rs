use crate::{http::wait, stop::Stop};
use anyhow::{Context, Result, anyhow, ensure};
use block2::RcBlock;
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSBundle, NSError, NSOperationQueue, NSString, NSURL};
use objc2_speech::{
    SFSpeechRecognitionResult, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
    SFSpeechURLRecognitionRequest,
};
use std::{path::Path, sync::mpsc};

/// Returns the recognizer if it works without the network.
/// @return `Result<Retained<SFSpeechRecognizer>>` - the recognizer
pub(crate) fn ready() -> Result<Retained<SFSpeechRecognizer>> {
    let purpose = NSString::from_str("NSSpeechRecognitionUsageDescription");
    ensure!(
        NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&purpose)
            .is_some(),
        "macOS recognizes speech only for the ScubaDive app; here, use --whisper-model"
    );
    let recognizer = unsafe { SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()) };
    let recognizer = recognizer.context("macOS cannot recognize speech in your language")?;
    ensure!(
        unsafe { recognizer.supportsOnDeviceRecognition() },
        "Turn on Dictation in System Settings > Keyboard first"
    );
    Ok(recognizer)
}

/// Asks for permission the first time.
/// @param stop `&Stop` - ends the wait early
/// @return `Result<()>` - an error if it was refused
fn allow(stop: &Stop) -> Result<()> {
    let mut status = unsafe { SFSpeechRecognizer::authorizationStatus() };
    if status == SFSpeechRecognizerAuthorizationStatus::NotDetermined {
        let (tx, rx) = mpsc::channel();
        let answered = RcBlock::new(move |status| {
            let _ = tx.send(Ok(status));
        });
        unsafe { SFSpeechRecognizer::requestAuthorization(&answered) };
        status = wait(&rx, stop, "macOS did not answer")?;
    }
    ensure!(
        status == SFSpeechRecognizerAuthorizationStatus::Authorized,
        "Allow ScubaDive under Privacy & Security > Speech Recognition"
    );
    Ok(())
}

/// Transcribes a sound file on this computer.
/// @param file `&Path` - the sound file
/// @param stop `&Stop` - ends the wait early
/// @return `Result<String>` - the text
pub(crate) fn transcribe(file: &Path, stop: &Stop) -> Result<String> {
    let recognizer = ready()?;
    allow(stop)?;
    let file = NSString::from_str(file.to_str().context("the path is not text")?);
    let (tx, rx) = mpsc::channel();
    let heard = RcBlock::new(
        move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            let message = match unsafe { (result.as_ref(), error.as_ref()) } {
                (Some(result), _) if unsafe { result.isFinal() } => {
                    Ok(unsafe { result.bestTranscription().formattedString() }.to_string())
                }
                (_, Some(error)) if error.code() == NO_SPEECH => Ok(String::new()),
                (_, Some(error)) => Err(anyhow!("{}", error.localizedDescription())),
                _ => return,
            };
            let _ = tx.send(message);
        },
    );
    let task = unsafe {
        let request = SFSpeechURLRecognitionRequest::initWithURL(
            SFSpeechURLRecognitionRequest::alloc(),
            &NSURL::fileURLWithPath(&file),
        );
        request.setRequiresOnDeviceRecognition(true);
        request.setShouldReportPartialResults(false);
        recognizer.setQueue(&NSOperationQueue::new());
        recognizer.recognitionTaskWithRequest_resultHandler(&request, &heard)
    };
    let text = wait(&rx, stop, "macOS stopped listening");
    if text.is_err() {
        unsafe { task.cancel() };
    }
    text.context("could not recognize the speech")
}

const NO_SPEECH: isize = 1110;
