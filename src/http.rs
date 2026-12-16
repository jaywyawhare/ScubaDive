use crate::stop::Stop;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

const ATTEMPTS: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(600);

pub type Headers = Vec<(&'static str, String)>;

/// Reads a key from the environment or the system's password store.
pub fn key(name: &str) -> Option<String> {
    let set = std::env::var(name).ok().filter(|key| !key.is_empty());
    set.or_else(|| stored(name).ok()?.get_password().ok())
}

fn stored(name: &str) -> keyring::v1::Result<keyring::v1::Entry> {
    keyring::v1::Entry::new("ScubaDive", name)
}

/// Saves a key in the system's password store; an empty one is removed.
pub fn save_key(name: &str, key: &str) -> Result<()> {
    let entry = stored(name).context("no password store here; set the variable instead")?;
    match key.trim() {
        "" => entry.delete_credential(),
        key => entry.set_password(key),
    }
    .context("the password store refused")
}

pub fn bearer(key: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {key}"))
}

/// Joins a checked base URL and a path.
pub fn endpoint(base: &str, path: &str) -> Result<String> {
    check_url(base)?;
    Ok(format!("{}/{path}", base.trim_end_matches('/')))
}

/// Rejects plain HTTP except to this computer.
pub fn check_url(url: &str) -> Result<()> {
    if url.starts_with("https://") {
        return Ok(());
    }
    let rest = url
        .strip_prefix("http://")
        .with_context(|| format!("`{url}` is not an http(s) URL"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    ensure!(
        !authority.contains('@') && matches!(host, "localhost" | "127.0.0.1" | "::1"),
        "plain http is only allowed for this computer; use https for `{host}`"
    );
    Ok(())
}

pub fn post(url: &str, headers: &Headers, body: &Value, stop: &Stop) -> Result<Value> {
    let reply = post_bytes(url, headers, body, stop)?;
    serde_json::from_slice(&reply).context("the service did not return JSON")
}

pub fn post_bytes(url: &str, headers: &Headers, body: &Value, stop: &Stop) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(body)?;
    post_any(url, headers, "application/json", body, stop)
}

/// Sends a WAV file and a model name as a form.
pub fn post_form(
    url: &str,
    headers: &Headers,
    model: &str,
    wav: &[u8],
    stop: &Stop,
) -> Result<Vec<u8>> {
    const MARK: &str = "scubadive-5c8e1f0a7b3d49d2";
    ensure!(!model.contains(['\r', '\n']), "invalid model name");
    let mut body = format!(
        "--{MARK}\r\ncontent-disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
         --{MARK}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n\
         content-type: audio/wav\r\n\r\n"
    )
    .into_bytes();
    body.extend(wav);
    body.extend(format!("\r\n--{MARK}--\r\n").bytes());
    let kind = format!("multipart/form-data; boundary={MARK}");
    post_any(url, headers, &kind, body, stop)
}

fn post_any(
    url: &str,
    headers: &Headers,
    content_type: &str,
    body: Vec<u8>,
    stop: &Stop,
) -> Result<Vec<u8>> {
    request(url, headers, content_type, body, stop, |mut body| {
        Ok(body.read_to_vec()?)
    })
}

/// Posts JSON and returns the reply line by line as it arrives.
pub fn post_lines(url: &str, headers: &Headers, body: &Value, stop: &Stop) -> Result<Lines> {
    let body = serde_json::to_vec(body)?;
    request(url, headers, "application/json", body, stop, |body| {
        let (tx, lines) = mpsc::channel();
        let reader = BufReader::new(body.into_reader());
        thread::spawn(move || {
            for line in reader.lines() {
                if tx.send(line.map_err(Into::into)).is_err() {
                    break;
                }
            }
        });
        Ok(Lines(lines))
    })
}

pub struct Lines(Receiver<Result<String>>);

impl Lines {
    pub fn next(&self, stop: &Stop) -> Result<String> {
        wait(&self.0, stop, "the reply ended early")
    }
}

/// Waits for a message from a thread, unless a stop is requested.
fn wait<T>(from: &Receiver<Result<T>>, stop: &Stop, lost: &str) -> Result<T> {
    loop {
        match from.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => return message,
            Err(RecvTimeoutError::Timeout) if stop.requested() => bail!("stopped"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("{lost}"),
        }
    }
}

/// Sends a request until it succeeds or cannot, and reads the reply with `read`.
fn request<T: Send + 'static>(
    url: &str,
    headers: &Headers,
    content_type: &str,
    body: Vec<u8>,
    stop: &Stop,
    read: fn(ureq::Body) -> Result<T>,
) -> Result<T> {
    let mut headers = headers.clone();
    headers.push(("content-type", content_type.to_owned()));
    let headers = &headers;
    let mut pause = Duration::from_secs(2);
    for attempt in 1.. {
        let (status, retry_after, reply) = match send(url, headers, body.clone(), stop, read) {
            Ok(reply) => reply,
            Err(e) if attempt < ATTEMPTS && !stop.requested() => {
                eprintln!("  request failed ({e:#}), retrying");
                stop.sleep(pause);
                pause *= 2;
                continue;
            }
            Err(e) => return Err(e),
        };
        let reply = match reply {
            Ok(reply) => return Ok(reply),
            Err(problem) => problem,
        };
        let retry = matches!(status, 408 | 409 | 429 | 500..=599);
        if !retry || attempt >= ATTEMPTS || stop.requested() {
            let short: String = String::from_utf8_lossy(&reply).chars().take(600).collect();
            bail!("the service returned HTTP {status}: {short}");
        }
        eprintln!("  HTTP {status}, retrying");
        stop.sleep(retry_after.unwrap_or(pause).min(Duration::from_secs(60)));
        pause *= 2;
    }
    unreachable!()
}

/// A status, when to retry, and the reply or the error body.
type Reply<T> = (u16, Option<Duration>, Result<T, Vec<u8>>);

fn send<T: Send + 'static>(
    url: &str,
    headers: &Headers,
    body: Vec<u8>,
    stop: &Stop,
    read: fn(ureq::Body) -> Result<T>,
) -> Result<Reply<T>> {
    ensure!(!stop.requested(), "stopped");
    let (tx, rx) = mpsc::channel();
    let (url, headers) = (url.to_owned(), headers.clone());
    thread::spawn(move || {
        let _ = tx.send(send_blocking(&url, &headers, &body, read));
    });
    wait(&rx, stop, "the request thread failed")
}

fn send_blocking<T>(
    url: &str,
    headers: &Headers,
    body: &[u8],
    read: fn(ureq::Body) -> Result<T>,
) -> Result<Reply<T>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent("scubadive")
        .build()
        .into();
    let mut request = agent.post(url);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let response = request.send(body).map_err(|e| anyhow!("{e}"))?;
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .map(Duration::from_secs);
    let status = response.status();
    let reply = if status.is_success() {
        Ok(read(response.into_body())?)
    } else {
        Err(response.into_body().read_to_vec()?)
    };
    Ok((status.as_u16(), retry_after, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_for_this_computer() {
        for ok in [
            "https://api.example.com",
            "http://localhost:11434/v1",
            "http://[::1]:80/",
        ] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://example.com",
            "http://localhost.evil.com",
            "http://localhost:80@evil.com",
            "ftp://x",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
