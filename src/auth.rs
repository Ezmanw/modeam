//! Signing in with a Microsoft account, in a browser on this device or by approving a code on
//! another one. Passwords are only ever typed on Microsoft's own page.

use crate::download::write_atomic;
use crate::paths::Paths;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SCOPE: &str = "XboxLive.signin offline_access";

/// Modeam's Microsoft app ID. It isn't a secret, but Microsoft has to approve it for Minecraft.
/// It goes in the `CLIENT_ID` file at the top of the project. The environment variable
/// `MODEAM_CLIENT_ID` overrides it, for trying one out.
pub fn client_id() -> Option<String> {
    let id = std::env::var("MODEAM_CLIENT_ID").unwrap_or_else(|_| include_str!("../CLIENT_ID").into());
    Some(id.trim().to_string()).filter(|s| !s.is_empty())
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Account {
    pub name: String,
    pub uuid: String,
    /// Lasts about a day.
    pub game_token: String,
    pub game_token_ends: u64,
    /// Gets new game tokens without signing in again.
    refresh_token: String,
}

impl Account {
    fn file(paths: &Paths) -> PathBuf {
        paths.root.join("account.json")
    }

    pub fn load(paths: &Paths) -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::file(paths)).ok()?).ok()
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        // Only this user may read it, and that has to be true before the tokens are written.
        let file = Self::file(paths);
        let tmp = paths.root.join("account.json.tmp");
        fs::create_dir_all(&paths.root)?;
        let _ = fs::remove_file(&tmp);
        fs::write(&tmp, b"")?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        write_atomic(&file, &serde_json::to_vec(self)?)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    pub fn forget(paths: &Paths) -> Result<()> {
        match fs::remove_file(Self::file(paths)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn is_fresh(&self) -> bool {
        self.game_token_ends > now() + 600
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What to show the player while they sign in.
#[derive(Clone, Deserialize)]
pub struct Code {
    pub user_code: String,
    pub verification_uri: String,
    device_code: String,
    expires_in: u64,
    #[serde(default = "five")]
    interval: u64,
}

fn five() -> u64 {
    5
}

impl Code {
    /// A link that fills the code in, for the QR code.
    pub fn link(&self) -> String {
        let uri = self.verification_uri.trim_end_matches('/');
        format!("{uri}?otc={}", self.user_code)
    }
}

/// A sign-in page waiting for a browser on this device to come back from it.
pub struct Browser {
    /// Microsoft's sign-in page.
    pub url: String,
    listener: TcpListener,
    redirect: String,
    /// Proves the answer belongs to this request, and that only we can use it.
    state: String,
    verifier: String,
}

fn random() -> Result<String> {
    let mut b = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(base64url(&b))
}

fn base64url(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        (0..=c.len()).for_each(|i| out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char));
    }
    out
}

impl Browser {
    /// Checks for a browser coming back, without waiting. Gives the code Microsoft sent.
    fn poll(&self) -> Result<Option<String>> {
        let Ok((mut s, _)) = self.listener.accept() else { return Ok(None) };
        let Some(line) = request_line(&mut s) else { return Ok(None) };
        let query = line.split(' ').nth(1).and_then(|p| p.strip_prefix("/?")).unwrap_or("");
        let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(decode);
        // Browsers also ask for icons, and other programs could knock here.
        if get("state").as_ref() != Some(&self.state) {
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return Ok(None);
        }
        let code = get("code");
        let text = if code.is_some() { "All done here. Go back to Modeam." } else { "Sign-in was cancelled. Go back to Modeam to try again." };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>Modeam</title><body style=\"margin:0;height:100vh;display:grid;\
             place-items:center;background:#264378;color:#fff4e6;font:700 28px system-ui,sans-serif\">{text}"
        );
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        match code {
            Some(c) => Ok(Some(c)),
            None => bail!("sign-in was cancelled in the browser"),
        }
    }
}

fn request_line(s: &mut TcpStream) -> Option<String> {
    s.set_nonblocking(false).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let (mut all, mut buf) = (Vec::new(), [0u8; 4096]);
    while !all.windows(4).any(|w| w == b"\r\n\r\n") && all.len() < 32 * 1024 {
        match s.read(&mut buf) {
            Ok(n) if n > 0 => all.extend(&buf[..n]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&all).lines().next().map(str::to_string)
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The saved sign-in no longer works, and the player has to do it again.
#[derive(Debug)]
pub struct Expired;

impl std::fmt::Display for Expired {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "your sign-in has run out. Sign in again to keep playing")
    }
}
impl std::error::Error for Expired {}

pub struct SignIn {
    client_id: String,
    agent: ureq::Agent,
    login: String,
    xbox: String,
    xsts: String,
    game: String,
}

impl SignIn {
    pub fn new(client_id: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(concat!("modeam/", env!("CARGO_PKG_VERSION")))
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false) // the reasons are in the response
            .build()
            .into();
        // Lets the whole flow be tried without Microsoft. Never part of release builds.
        #[cfg(debug_assertions)]
        if let Ok(b) = std::env::var("MODEAM_TEST_SERVER") {
            return Self { client_id: client_id.into(), agent, login: b.clone(), xbox: b.clone(), xsts: b.clone(), game: b };
        }
        Self {
            client_id: client_id.trim().into(),
            agent,
            login: "https://login.microsoftonline.com/consumers/oauth2/v2.0".into(),
            xbox: "https://user.auth.xboxlive.com".into(),
            xsts: "https://xsts.auth.xboxlive.com".into(),
            game: "https://api.minecraftservices.com".into(),
        }
    }

    pub fn begin(&self) -> Result<Code> {
        let (status, v) = self.form("devicecode", &[("client_id", &self.client_id), ("scope", SCOPE)])?;
        if status != 200 {
            bail!("Microsoft doesn't accept this copy of Modeam: {}", reason(&v));
        }
        serde_json::from_value(v).context("Microsoft sent an unexpected answer")
    }

    /// Prepares signing in with a browser on this device.
    pub fn browser(&self) -> Result<Browser> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (state, verifier) = (random()?, random()?);
        let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
        let url = format!(
            "{}/authorize?client_id={}&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A{port}&scope={}\
             &state={state}&code_challenge={challenge}&code_challenge_method=S256&prompt=select_account",
            self.login,
            self.client_id,
            SCOPE.replace(' ', "%20")
        );
        Ok(Browser { url, listener, redirect: format!("http://localhost:{port}"), state, verifier })
    }

    /// Waits for the player to finish, on this device or with the code on another, whichever
    /// comes first. Returns None if `cancel` is set.
    pub fn wait(&self, code: &Code, browser: &Browser, cancel: &AtomicBool) -> Result<Option<Account>> {
        let end = Instant::now() + Duration::from_secs(code.expires_in);
        let mut every = Duration::from_secs(code.interval);
        loop {
            let next = Instant::now() + every;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                if let Some(c) = browser.poll()? {
                    return self.trade(&c, browser).map(Some);
                }
                if Instant::now() >= next {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if Instant::now() > end {
                bail!("that code ran out");
            }
            let grant = "urn:ietf:params:oauth:grant-type:device_code";
            let r = self.form("token", &[("grant_type", grant), ("client_id", &self.client_id), ("device_code", &code.device_code)]);
            // The connection dropping for a moment shouldn't end the wait.
            let Ok((status, v)) = r else { continue };
            if status == 200 {
                return self.finish(&v).map(Some);
            }
            match v["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => every += Duration::from_secs(5),
                Some("authorization_declined" | "access_denied") => bail!("sign-in was turned down on the other device"),
                Some("expired_token") => bail!("that code ran out"),
                _ => bail!("Microsoft couldn't sign you in: {}", reason(&v)),
            }
        }
    }

    fn trade(&self, code: &str, b: &Browser) -> Result<Account> {
        let (status, v) = self.form(
            "token",
            &[("grant_type", "authorization_code"), ("client_id", &self.client_id), ("code", code), ("redirect_uri", &b.redirect), ("code_verifier", &b.verifier)],
        )?;
        if status != 200 {
            bail!("Microsoft couldn't sign you in: {}", reason(&v));
        }
        self.finish(&v)
    }

    /// Gets a new game token for someone who signed in before.
    pub fn renew(&self, a: &Account) -> Result<Account> {
        let (status, v) = self.form(
            "token",
            &[("grant_type", "refresh_token"), ("client_id", &self.client_id), ("refresh_token", &a.refresh_token), ("scope", SCOPE)],
        )?;
        match (status, v["error"].as_str()) {
            (200, _) => self.finish(&v),
            (_, Some("invalid_grant" | "interaction_required")) => Err(Expired.into()),
            _ => bail!("Microsoft couldn't renew your sign-in: {}", reason(&v)),
        }
    }

    /// Trades a Microsoft token for an Xbox one, then for a Minecraft one.
    fn finish(&self, ms: &Value) -> Result<Account> {
        let field = |v: &Value, k: &str| v[k].as_str().map(str::to_string).with_context(|| format!("sign-in answer had no {k}"));
        let xbox = json!({
            "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={}", field(ms, "access_token")?) },
            "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT"
        });
        let (status, v) = self.json(&format!("{}/user/authenticate", self.xbox), &xbox)?;
        if status != 200 {
            bail!("Xbox couldn't sign you in (error {status})");
        }
        let xsts = json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [field(&v, "Token")?] },
            "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT"
        });
        let (status, v) = self.json(&format!("{}/xsts/authorize", self.xsts), &xsts)?;
        if status != 200 {
            bail!(match v["XErr"].as_u64() {
                Some(2148916233) => "this Microsoft account has no Xbox profile yet. Make one at xbox.com, then try again".to_string(),
                Some(2148916235) => "Xbox isn't available in this account's country".into(),
                Some(2148916236 | 2148916237) => "this account needs an age check at xbox.com first".into(),
                Some(2148916238) => "this is a child account. An adult has to add it to their Microsoft family first".into(),
                _ => format!("Xbox couldn't sign you in (error {status})"),
            });
        }
        let user = v["DisplayClaims"]["xui"][0]["uhs"].as_str().context("Xbox sent an unexpected answer")?;
        let id = json!({ "identityToken": format!("XBL3.0 x={user};{}", field(&v, "Token")?) });
        let (status, v) = self.json(&format!("{}/authentication/login_with_xbox", self.game), &id)?;
        match status {
            200 => {}
            403 => bail!("Minecraft hasn't approved this copy of Modeam yet"),
            429 => bail!("too many sign-ins in a row. Wait a minute and try again"),
            _ => bail!("Minecraft couldn't sign you in (error {status})"),
        }
        let token = field(&v, "access_token")?;
        let ends = now() + v["expires_in"].as_u64().unwrap_or(3600);

        let mut res = self
            .agent
            .get(format!("{}/minecraft/profile", self.game))
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .context("couldn't reach Minecraft")?;
        let status = res.status().as_u16();
        if status == 404 {
            bail!("this account doesn't own Minecraft Java, or has no player name yet");
        }
        if status != 200 {
            bail!("Minecraft couldn't load your profile (error {status})");
        }
        let v: Value = res.body_mut().read_json()?;
        Ok(Account {
            name: field(&v, "name")?,
            uuid: field(&v, "id")?,
            game_token: token,
            game_token_ends: ends,
            refresh_token: field(ms, "refresh_token")?,
        })
    }

    fn form(&self, path: &str, fields: &[(&str, &str)]) -> Result<(u16, Value)> {
        let r = self.agent.post(format!("{}/{path}", self.login)).send_form(fields.iter().copied());
        read(r.context("couldn't reach Microsoft")?)
    }

    fn json(&self, url: &str, body: &Value) -> Result<(u16, Value)> {
        read(self.agent.post(url).header("Accept", "application/json").send_json(body).context("couldn't reach Microsoft")?)
    }
}

fn read(mut r: ureq::http::Response<ureq::Body>) -> Result<(u16, Value)> {
    let status = r.status().as_u16();
    Ok((status, r.body_mut().read_json().unwrap_or(Value::Null)))
}

/// The first line of Microsoft's explanation; the rest is tracing codes.
fn reason(v: &Value) -> String {
    let s = v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("no reason given");
    s.lines().next().unwrap_or(s).split(" Trace ID").next().unwrap_or(s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each request in turn, and returns what was asked.
    fn server(answers: Vec<(&'static str, u16, &'static str)>) -> (SignIn, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (path, status, body) in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut req = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = s.read(&mut buf).unwrap();
                    req.extend(&buf[..n]);
                    let text = String::from_utf8_lossy(&req).to_string();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.parse::<usize>().unwrap()));
                        if head.to_lowercase().contains("chunked") && !rest.ends_with("0\r\n\r\n") {
                            continue;
                        }
                        if rest.len() >= len.unwrap_or(0) {
                            assert!(head.contains(path), "expected {path}, got {head}");
                            seen.push(text);
                            break;
                        }
                    }
                }
                write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        let mut a = SignIn::new("test-app");
        (a.login, a.xbox, a.xsts, a.game) = (base.clone(), base.clone(), base.clone(), base);
        (a, t)
    }

    const CODE: &str = r#"{"user_code":"ABCD1234","device_code":"dev","verification_uri":"https://www.microsoft.com/link","expires_in":900,"interval":0}"#;
    const TOKEN: &str = r#"{"access_token":"ms","refresh_token":"r2"}"#;
    const XBOX: &str = r#"{"Token":"xt","DisplayClaims":{"xui":[{"uhs":"hash"}]}}"#;

    #[test]
    fn whole_flow_and_saving() {
        let (a, t) = server(vec![
            ("/devicecode", 200, CODE),
            ("/token", 400, r#"{"error":"authorization_pending"}"#),
            ("/token", 200, TOKEN),
            ("/user/authenticate", 200, XBOX),
            ("/xsts/authorize", 200, XBOX),
            ("/authentication/login_with_xbox", 200, r#"{"access_token":"mc","expires_in":86400}"#),
            ("/minecraft/profile", 200, r#"{"id":"abc","name":"Steve"}"#),
        ]);
        let code = a.begin().unwrap();
        assert_eq!(code.link(), "https://www.microsoft.com/link?otc=ABCD1234");
        let acc = a.wait(&code, &a.browser().unwrap(), &AtomicBool::new(false)).unwrap().unwrap();
        assert_eq!((acc.name.as_str(), acc.game_token.as_str(), acc.is_fresh()), ("Steve", "mc", true));
        let seen = t.join().unwrap();
        assert!(seen[3].contains("d=ms") && seen[5].contains("XBL3.0 x=hash;xt") && seen[6].contains("Bearer mc"));

        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path());
        acc.save(&paths).unwrap();
        assert_eq!(fs::metadata(Account::file(&paths)).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Account::load(&paths).unwrap().refresh_token, "r2");
        Account::forget(&paths).unwrap();
        assert!(Account::load(&paths).is_none());
    }

    #[test]
    fn problems_are_explained() {
        let child = r#"{"XErr":2148916238}"#;
        let (a, _t) = server(vec![("/token", 200, TOKEN), ("/user/authenticate", 200, XBOX), ("/xsts/authorize", 401, child)]);
        let code: Code = serde_json::from_str(CODE).unwrap();
        assert!(a.wait(&code, &a.browser().unwrap(), &AtomicBool::new(false)).err().unwrap().to_string().contains("child account"));

        let old = Account { name: "S".into(), uuid: "u".into(), game_token: "t".into(), game_token_ends: 0, refresh_token: "r".into() };
        assert!(!old.is_fresh());
        let (a, _t) = server(vec![("/token", 400, r#"{"error":"invalid_grant"}"#)]);
        assert!(a.renew(&old).err().unwrap().is::<Expired>());

        let (a, _t) = server(vec![]);
        assert!(a.wait(&code, &a.browser().unwrap(), &AtomicBool::new(true)).unwrap().is_none());
    }

    #[test]
    fn browser_sign_in() {
        // The example from RFC 7636.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(base64url(&Sha256::digest(v.as_bytes())), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

        let (a, t) = server(vec![
            ("/token", 200, TOKEN),
            ("/user/authenticate", 200, XBOX),
            ("/xsts/authorize", 200, XBOX),
            ("/authentication/login_with_xbox", 200, r#"{"access_token":"mc","expires_in":86400}"#),
            ("/minecraft/profile", 200, r#"{"id":"abc","name":"Alex"}"#),
        ]);
        let b = a.browser().unwrap();
        let (addr, state) = (b.listener.local_addr().unwrap(), b.state.clone());
        let visit = move |path: String| {
            let mut s = TcpStream::connect(addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            r
        };
        let visitor = std::thread::spawn(move || {
            assert!(visit("/favicon.ico".into()).contains("404"));
            assert!(visit("/?code=stolen&state=wrong".into()).contains("404"));
            assert!(visit(format!("/?code=M.a%2Bb&state={state}")).contains("All done"));
        });
        let code: Code = serde_json::from_str(&CODE.replace(r#""interval":0"#, r#""interval":60"#)).unwrap();
        let acc = a.wait(&code, &b, &AtomicBool::new(false)).unwrap().unwrap();
        visitor.join().unwrap();
        assert_eq!(acc.name, "Alex");
        let sent = &t.join().unwrap()[0];
        assert!(sent.contains("code=M.a%2Bb") && sent.contains(&format!("code_verifier={}", b.verifier)));
    }
}
