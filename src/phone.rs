use crate::{
    desktop::{self, Awake},
    pipe::Said,
    screen::Detail,
    stop::Stop,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const PAGE: &str = include_str!("phone.html");
const SCRIPT: &str = include_str!("phone.js");
const PORT: &str = "8443";
const SETUP: Duration = Duration::from_secs(20);
const LARGEST: usize = 16 * 1024;

pub type View = Arc<Mutex<Value>>;

pub struct Phone {
    pub url: String,
    stop: Stop,
    address: SocketAddr,
    tailscale: PathBuf,
    _awake: Option<Awake>,
}

struct Guest {
    token: String,
    owner: String,
    view: View,
    said: Box<dyn Fn(Said) + Send + Sync>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    me: Peer,
    user: HashMap<String, User>,
}

#[derive(Deserialize)]
struct Peer {
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "UserID")]
    user_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct User {
    login_name: String,
}

impl Phone {
    /// Serves the phone page and shares it with the user's own devices through Tailscale.
    /// @param view `View` - what the phone shows
    /// @param said `impl Fn(Said) + Send + Sync + 'static` - where the phone's answers go
    /// @return `Result<Self>` - the link, closed when dropped
    pub fn start(view: View, said: impl Fn(Said) + Send + Sync + 'static) -> Result<Self> {
        let tailscale = tailscale().context("install Tailscale on this computer and your phone")?;
        let output = Command::new(&tailscale)
            .args(["status", "--json"])
            .output()?;
        let status: Status = serde_json::from_slice(&output.stdout)
            .context("Tailscale did not say who is signed in")?;
        ensure!(
            status.backend_state == "Running",
            "Tailscale is not connected"
        );
        let host = status.me.dns_name.trim_end_matches('.').to_owned();
        ensure!(!host.is_empty(), "turn on MagicDNS in Tailscale");
        let owner = status.user.get(&status.me.user_id.to_string());
        let owner = owner.context("Tailscale did not say who is signed in")?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        share(&tailscale, &format!("http://{address}"))?;
        let token = secret()?;
        let stop = Stop::default();
        let guest = Arc::new(Guest {
            token: token.clone(),
            owner: owner.login_name.clone(),
            view,
            said: Box::new(said),
        });
        let open = stop.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if open.requested() {
                    break;
                }
                let guest = guest.clone();
                thread::spawn(move || stream.map(|s| guest.answer(s)));
            }
        });
        Ok(Self {
            url: format!("https://{host}:{PORT}/#{token}"),
            stop,
            address,
            tailscale,
            _awake: desktop::stay_awake()
                .inspect_err(|e| eprintln!("{e:#}."))
                .ok(),
        })
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.stop.trigger();
        let _ = TcpStream::connect(self.address);
        let off = Command::new(&self.tailscale)
            .args(["serve", &format!("--https={PORT}"), "off"])
            .output();
        if !off.is_ok_and(|o| o.status.success()) {
            eprintln!("Run `tailscale serve --https={PORT} off` to stop sharing.");
        }
    }
}

impl Guest {
    /// Answers one request from the phone.
    /// @param stream `TcpStream` - the connection
    /// @return `Result<()>` - an error if the connection broke
    fn answer(&self, mut stream: TcpStream) -> Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut reader = BufReader::new(stream.try_clone()?).take(LARGEST as u64);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut words = line.split_whitespace().map(str::to_owned);
        let (method, path) = (
            words.next().unwrap_or_default(),
            words.next().unwrap_or_default(),
        );
        let mut headers = HashMap::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_lowercase(), value.trim().to_owned());
            }
        }
        let length = headers.get("content-length").and_then(|l| l.parse().ok());
        let mut body = vec![0; length.unwrap_or(0).min(LARGEST)];
        reader.read_exact(&mut body)?;
        let (status, kind, content) = match (method.as_str(), path.as_str()) {
            ("GET", "/") => (200, "text/html; charset=utf-8", PAGE.as_bytes().to_vec()),
            ("GET", "/phone.js") => (200, "text/javascript", SCRIPT.as_bytes().to_vec()),
            _ if !self.allowed(&headers) => (401, "text/plain", b"Scan the code again.".to_vec()),
            ("GET", "/state") => {
                let view = self.view.lock().map(|v| v.to_string()).unwrap_or_default();
                (200, "application/json", view.into_bytes())
            }
            ("GET", "/screen") => match screen() {
                Ok(jpeg) => (200, "image/jpeg", jpeg),
                Err(e) => (503, "text/plain", format!("{e:#}").into_bytes()),
            },
            ("POST", "/say") => match serde_json::from_slice(&body) {
                Ok(said) => {
                    (self.said)(said);
                    (200, "text/plain", vec![])
                }
                Err(_) => (400, "text/plain", vec![]),
            },
            _ => (404, "text/plain", vec![]),
        };
        let head = format!(
            "HTTP/1.1 {status} \r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n\
             X-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; \
             img-src 'self' blob:; style-src 'self' 'unsafe-inline'\r\nConnection: close\r\n\r\n",
            content.len()
        );
        stream.write_all(head.as_bytes())?;
        Ok(stream.write_all(&content)?)
    }

    /// Tells whether a request has the secret and comes from the owner's Tailscale account.
    /// @param headers `&HashMap<String, String>` - its headers, names in lower case
    /// @return `bool` - true if it may see and control the computer
    fn allowed(&self, headers: &HashMap<String, String>) -> bool {
        let secret = headers
            .get("authorization")
            .and_then(|a| a.strip_prefix("Bearer "));
        let owner = headers.get("tailscale-user-login");
        secret.is_some_and(|s| same(s.as_bytes(), self.token.as_bytes()))
            && owner.is_some_and(|o| *o == self.owner)
    }
}

/// Compares two secrets in constant time.
/// @param a `&[u8]` - one
/// @param b `&[u8]` - the other
/// @return `bool` - true if they are equal
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |all, (x, y)| all | (x ^ y)) == 0
}

/// Makes a secret for the link.
/// @return `Result<String>` - 64 hex digits
fn secret() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Captures the main monitor for the phone.
/// @return `Result<Vec<u8>>` - the JPEG file
fn screen() -> Result<Vec<u8>> {
    desktop::camera(None, Detail::Standard)?()?.jpeg()
}

/// Finds the Tailscale command.
/// @return `Option<PathBuf>` - its path, if it runs
fn tailscale() -> Option<PathBuf> {
    [
        "tailscale",
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        r"C:\Program Files\Tailscale\tailscale.exe",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| {
        let version = Command::new(path).arg("version").output();
        version.is_ok_and(|o| o.status.success())
    })
}

/// Shares a local address on the tailnet over HTTPS.
/// @param tailscale `&PathBuf` - the Tailscale command
/// @param target `&str` - the local address
/// @return `Result<()>` - an error that says what to turn on
fn share(tailscale: &PathBuf, target: &str) -> Result<()> {
    let mut child = Command::new(tailscale)
        .args(["serve", "--bg", &format!("--https={PORT}"), target])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let since = Instant::now();
    while child.try_wait()?.is_none() && since.elapsed() < SETUP {
        thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let output = child.wait_with_output()?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    match said
        .split_whitespace()
        .find(|word| word.starts_with("https://"))
    {
        Some(link) => bail!("turn on HTTPS for your tailnet at {link}, then try again"),
        None => bail!("Tailscale could not share it: {}", said.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends one request to a guest and returns the status line.
    /// @param guest `Arc<Guest>` - who answers
    /// @param request `String` - the raw request
    /// @return `String` - the reply
    fn ask(guest: Arc<Guest>, request: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let served = thread::spawn(move || guest.answer(listener.accept().unwrap().0));
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        served.join().unwrap().unwrap();
        reply
    }

    #[test]
    fn only_the_owner_with_the_secret_gets_in() {
        let heard = Arc::new(Mutex::new(vec![]));
        let kept = heard.clone();
        let guest = Arc::new(Guest {
            token: secret().unwrap(),
            owner: "me@example.com".into(),
            view: Arc::new(Mutex::new(serde_json::json!({"status": "Typing"}))),
            said: Box::new(move |said| kept.lock().unwrap().push(said)),
        });
        let request = |path: &str, token: &str, owner: &str, body: &str| {
            format!(
                "{} {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nTailscale-User-Login: \
                 {owner}\r\nContent-Length: {}\r\n\r\n{body}",
                if body.is_empty() { "GET" } else { "POST" },
                body.len()
            )
        };
        let token = guest.token.clone();
        let page = ask(guest.clone(), "GET / HTTP/1.1\r\n\r\n".into());
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("phone.js"));
        let state = ask(
            guest.clone(),
            request("/state", &token, "me@example.com", ""),
        );
        assert!(state.starts_with("HTTP/1.1 200") && state.ends_with(r#"{"status":"Typing"}"#));
        let stranger = ask(
            guest.clone(),
            request("/state", &token, "you@example.com", ""),
        );
        assert!(stranger.starts_with("HTTP/1.1 401"));
        let guessed = ask(
            guest.clone(),
            request("/state", &"0".repeat(64), "me@example.com", ""),
        );
        assert!(guessed.starts_with("HTTP/1.1 401"));
        let said = request("/say", &token, "me@example.com", r#"{"Text":"open Notes"}"#);
        assert!(ask(guest.clone(), said).starts_with("HTTP/1.1 200"));
        let denied = request("/say", &token, "you@example.com", r#""Allow""#);
        assert!(ask(guest, denied).starts_with("HTTP/1.1 401"));
        assert_eq!(*heard.lock().unwrap(), [Said::Text("open Notes".into())]);
    }
}
