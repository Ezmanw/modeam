use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

const WORKERS: usize = 12;
const ATTEMPTS: u32 = 4;

#[derive(Clone, Debug)]
pub struct Item {
    pub url: String,
    pub path: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub label: String,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

pub struct Downloader {
    agent: ureq::Agent,
    on_progress: Box<dyn Fn(&Progress) + Send + Sync>,
    /// Set from any thread to stop. Finished files are kept, so running again resumes.
    pub cancel: AtomicBool,
    /// Hash files already on disk instead of trusting their size.
    pub verify: bool,
}

impl Downloader {
    pub fn new(on_progress: impl Fn(&Progress) + Send + Sync + 'static) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(concat!("modeam/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(300)))
            .build()
            .into();
        Self {
            agent,
            on_progress: Box::new(on_progress),
            cancel: AtomicBool::new(false),
            verify: false,
        }
    }

    pub fn json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let body = self.retry(url, || Ok(self.agent.get(url).call()?.body_mut().read_to_vec()?))?;
        serde_json::from_slice(&body).with_context(|| format!("unexpected response from {url}"))
    }

    pub fn text(&self, url: &str) -> Result<String> {
        self.retry(url, || Ok(self.agent.get(url).call()?.body_mut().read_to_string()?))
    }

    pub fn fetch(&self, item: &Item) -> Result<()> {
        self.fetch_all("Downloading", vec![item.clone()])
    }

    /// Downloads everything that isn't already on disk, in parallel.
    pub fn fetch_all(&self, label: &str, items: Vec<Item>) -> Result<()> {
        // Many assets share a hash, and two workers must never write the same file.
        let mut seen = HashSet::new();
        let unique: Vec<Item> = items.into_iter().filter(|i| seen.insert(i.path.clone())).collect();
        let mut todo = Vec::new();
        for item in unique {
            if !self.is_present(&item) {
                todo.push(item);
            }
        }
        if todo.is_empty() {
            return Ok(());
        }

        let total_bytes = todo.iter().filter_map(|i| i.size).sum();
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let bytes = AtomicU64::new(0);
        let error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let failed = AtomicBool::new(false);

        std::thread::scope(|s| {
            for _ in 0..WORKERS.min(todo.len()) {
                s.spawn(|| {
                    while !failed.load(Ordering::Relaxed) {
                        let Some(item) = todo.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                        match self.fetch_one(item) {
                            Ok(n) => {
                                let files_done = done.fetch_add(1, Ordering::Relaxed) + 1;
                                let bytes_done = bytes.fetch_add(n, Ordering::Relaxed) + n;
                                (self.on_progress)(&Progress {
                                    label: label.to_string(),
                                    files_done,
                                    files_total: todo.len(),
                                    bytes_done,
                                    bytes_total: total_bytes,
                                });
                            }
                            Err(e) => {
                                failed.store(true, Ordering::Relaxed);
                                error.lock().unwrap().get_or_insert(e);
                            }
                        }
                    }
                });
            }
        });
        match error.into_inner().unwrap() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn is_present(&self, item: &Item) -> bool {
        let Ok(meta) = fs::metadata(&item.path) else { return false };
        if !meta.is_file() || item.size.is_some_and(|s| s != meta.len()) {
            return false;
        }
        match (&item.sha1, self.verify) {
            (Some(want), true) => hash_file(&item.path).is_ok_and(|got| got.eq_ignore_ascii_case(want)),
            _ => true,
        }
    }

    fn fetch_one(&self, item: &Item) -> Result<u64> {
        let dir = item.path.parent().context("download path has no parent")?;
        fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
        let mut part = item.path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);

        let n = self.retry(&item.url, || {
            let mut res = self.agent.get(&item.url).call()?;
            let mut body = res.body_mut().as_reader();
            let mut out = File::create(&part)?;
            let mut hash = Sha1::new();
            let mut buf = vec![0u8; 64 * 1024];
            let mut n = 0u64;
            loop {
                self.check_cancel()?;
                let r = body.read(&mut buf)?;
                if r == 0 {
                    break;
                }
                out.write_all(&buf[..r])?;
                hash.update(&buf[..r]);
                n += r as u64;
            }
            if item.size.is_some_and(|s| s != n) {
                bail!("incomplete download ({n} bytes)");
            }
            let got = hex(&hash.finalize());
            if item.sha1.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(&got)) {
                bail!("checksum mismatch");
            }
            Ok(n)
        });
        // Only complete, verified files ever get the real name.
        match n {
            Ok(n) => {
                fs::rename(&part, &item.path)?;
                Ok(n)
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                Err(e)
            }
        }
    }

    fn check_cancel(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        Ok(())
    }

    fn retry<T>(&self, url: &str, f: impl Fn() -> Result<T>) -> Result<T> {
        let mut last = anyhow!("not attempted");
        for attempt in 0..ATTEMPTS {
            self.check_cancel()?;
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(500 << attempt));
            }
            match f() {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let permanent = matches!(e.downcast_ref::<ureq::Error>(),
                        Some(ureq::Error::StatusCode(c)) if (400..500).contains(c) && *c != 429 && *c != 408);
                    last = e;
                    if permanent {
                        break;
                    }
                }
            }
        }
        self.check_cancel()?;
        Err(last.context(format!("couldn't download {url}")))
    }
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha1::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Writes via a temporary file so a crash or power loss can't leave half a file behind.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let mut tmp = path.to_path_buf().into_os_string();
    tmp.push(".tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_catches_same_size_corruption() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("f");
        fs::write(&path, b"hellO").unwrap();
        let item = Item {
            url: String::new(),
            path,
            sha1: Some("aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d".into()), // "hello"
            size: Some(5),
        };
        let mut dl = Downloader::new(|_| {});
        assert!(dl.is_present(&item));
        dl.verify = true;
        assert!(!dl.is_present(&item));
        fs::write(&item.path, b"hello").unwrap();
        assert!(dl.is_present(&item));
        fs::write(&item.path, b"hel").unwrap();
        dl.verify = false;
        assert!(!dl.is_present(&item));
    }
}
