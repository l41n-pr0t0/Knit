//! What both ways of a file transfer share (ADR-079): its progress line, the receiving side with
//! cancel, and partial files, which continue where they stopped.
//!
//! `transfer <device> in|out <files done> <files> <percent> <bytes> <total> <bytes/s> "<file>" "<device name>"`
//! about twice a second, then one
//! `transfer-end <device> in|out done|canceled|failed|waiting <files> "<last file>" "<device name>"`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};

use klink_protocol::NetworkPacket;
use klink_protocol::share::{KEY_NUMBER_OF_FILES, KEY_TOTAL_PAYLOAD_SIZE};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};

use crate::core::emit;
use crate::failure::{CODES, Failure};
use crate::lan::{IncomingPayload, Link};

/// "How much of this file do you have?", and the answer. Only to devices that announce it.
pub const PACKET_TYPE_RESUME: &str = "kdeconnect.share.request.resume";
pub const PACKET_TYPE_OFFSET: &str = "kdeconnect.share.request.offset";
/// Either side stops the transfer; `sending` says which side it was.
pub const PACKET_TYPE_CANCEL: &str = "kdeconnect.share.request.cancel";
/// More files are still being added, so the totals are not final.
pub const KEY_COUNTING: &str = "counting";
pub const KEY_FILE_NUMBER: &str = "fileNumber";
pub const KEY_BYTES_BEFORE: &str = "bytesBefore";

pub const TICK: Duration = Duration::from_millis(500);
/// How much of a partial file's end both sides compare before it is continued.
const TAIL: u64 = 1024 * 1024;
const KEEP_PARTS: Duration = Duration::from_secs(7 * 24 * 3600);

fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

pub struct Progress {
    device: String,
    device_name: String,
    way: &'static str,
    /// The file on its way, and its size.
    pub name: String,
    pub size: i64,
    pub current: Arc<AtomicU64>,
    pub done: i32,
    pub all: i32,
    /// Bytes of the files before this one.
    pub before: i64,
    pub total: i64,
    pub counting: bool,
    percent: i64,
    measured: Option<(Instant, i64)>,
    speed: f64,
}

impl Progress {
    pub fn new(device: &str, device_name: &str, way: &'static str) -> Self {
        Progress {
            device: device.into(),
            device_name: device_name.into(),
            way,
            name: String::new(),
            size: 0,
            current: Default::default(),
            done: 0,
            all: 0,
            before: 0,
            total: 0,
            counting: false,
            percent: 0,
            measured: None,
            speed: 0.0,
        }
    }

    /// The next file, of which the other side already has [offset] bytes.
    pub fn file(&mut self, name: &str, size: i64, offset: u64) {
        (self.name, self.size) = (name.into(), size.max(0));
        self.current = Arc::new(AtomicU64::new(offset));
        self.measured = None;
    }

    pub fn line(&mut self, now: Instant) -> String {
        let current = self.current.load(Ordering::Relaxed) as i64;
        let bytes = self.before + current;
        // While files are still being added their sizes are unknown: count files instead.
        let part = if self.counting || self.total <= 0 {
            let of_file = if self.size > 0 { current as f64 / self.size as f64 } else { 0.0 };
            (f64::from(self.done) + of_file) / f64::from(self.all.max(1))
        } else {
            bytes as f64 / self.total as f64
        };
        self.percent = self.percent.max((part * 100.0) as i64).clamp(0, 100);
        if let Some((at, had)) = self.measured
            && let secs @ 0.05.. = now.duration_since(at).as_secs_f64()
        {
            let speed = (bytes - had).max(0) as f64 / secs;
            self.speed = if self.speed == 0.0 { speed } else { self.speed * 0.6 + speed * 0.4 };
        }
        self.measured = Some((now, bytes));
        format!(
            "transfer {} {} {} {} {} {bytes} {} {} {} {}",
            self.device,
            self.way,
            self.done,
            self.all,
            self.percent,
            self.total.max(bytes),
            self.speed as i64,
            json(&self.name),
            json(&self.device_name)
        )
    }

    pub fn end(&self, how: &str, files: i32, last: &str) -> String {
        let (device, way) = (&self.device, self.way);
        format!("transfer-end {device} {way} {how} {files} {} {}", json(last), json(&self.device_name))
    }
}

/// Counts what is read through it, and stops when told to.
pub struct Counted<R> {
    pub inner: R,
    pub count: Arc<AtomicU64>,
    pub stop: Arc<AtomicBool>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Counted<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.stop.load(Ordering::Relaxed) {
            return Poll::Ready(Err(io::Error::other("canceled")));
        }
        let had = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        self.count.fetch_add((buf.filled().len() - had) as u64, Ordering::Relaxed);
        polled
    }
}

/// The name a file has in the download folder until all of it is there. The same file from the
/// same device gets the same one, so a second try finds the first.
pub fn part_name(device: &str, np: &NetworkPacket, size: i64) -> String {
    let mut h = Sha256::new();
    for s in [
        device,
        &np.get_string("relativePath", ""),
        &np.get_string("filename", ""),
        &size.to_string(),
        &np.get_long("lastModified", -1).to_string(),
    ] {
        h.update(s.as_bytes());
        h.update([0]);
    }
    let hash: String = h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!(".knit-{hash}.part")
}

/// Partial files nobody continued for a week.
pub fn drop_old_parts(dir: &Path, names: &[String]) {
    for name in names.iter().filter(|n| n.starts_with(".knit-") && n.ends_with(".part")) {
        let path = dir.join(name);
        let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if age.is_some_and(|a| a > KEEP_PARTS) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A fingerprint of the bytes just before [offset].
pub async fn tail(file: &mut tokio::fs::File, offset: u64) -> io::Result<String> {
    let from = offset.saturating_sub(TAIL);
    file.seek(io::SeekFrom::Start(from)).await?;
    let mut bytes = Vec::new();
    (&mut *file).take(offset - from).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 != offset - from {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// The answer to [PACKET_TYPE_RESUME].
pub async fn offset_packet(device: &str, asked: &NetworkPacket, downloads: &Path) -> NetworkPacket {
    let size = asked.get_long("size", -1);
    let path = downloads
        .join(crate::share::folder_of(&asked.get_string("relativePath", "")))
        .join(part_name(device, asked, size));
    let mut np = NetworkPacket::new(PACKET_TYPE_OFFSET);
    np.set_long("ask", asked.get_long("ask", -1));
    let have = async {
        let mut file = tokio::fs::File::open(&path).await?;
        let len = file.metadata().await?.len();
        Ok::<_, io::Error>((len, tail(&mut file, len).await?))
    };
    if let Ok((len, tail)) = have.await
        && i64::try_from(len).is_ok_and(|n| n > 0 && n <= size)
    {
        np.set_long("offset", len as i64);
        np.set_string("tail", &tail);
    }
    np
}

pub fn cancel_packet(sending: bool, code: &str) -> NetworkPacket {
    let mut np = NetworkPacket::new(PACKET_TYPE_CANCEL);
    np.set_boolean("sending", sending);
    np.set_string("code", code);
    np
}

/// The code of a cancel packet, if it is one of ours.
pub fn code_of(np: &NetworkPacket) -> &'static str {
    let code = np.get_string("code", "");
    CODES.iter().find(|c| **c == code).copied().unwrap_or("canceled")
}

struct Incoming {
    progress: Progress,
    /// Files being written now.
    active: u32,
    /// Counts the files, so that a wait can tell whether another one began.
    begun: u64,
    got: i32,
    last: String,
    /// Stopped, with the reason, here or by the sender.
    stopped: Option<(&'static str, bool)>,
}

/// The transfers coming in, by device.
#[derive(Default)]
pub struct Inbox(Mutex<HashMap<String, Incoming>>);

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Incoming>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stops what [device] sends. False when nothing is on its way.
    pub fn stop(&self, device: &str, code: &'static str, by_sender: bool) -> bool {
        let mut map = self.lock();
        let Some(t) = map.get_mut(device) else { return false };
        t.stopped = Some((code, by_sender));
        // Between two files nobody else would notice.
        if t.active == 0 {
            emit(t.progress.end(if code == "canceled" { code } else { "failed" }, t.got, &t.last));
            map.remove(device);
        }
        true
    }

    /// New totals from the sender.
    pub fn update(self: &Arc<Self>, device: &str, np: &NetworkPacket) {
        let mut map = self.lock();
        let Some(t) = map.get_mut(device) else { return };
        totals(&mut t.progress, np);
        let (idle, begun) = (t.active == 0, t.begun);
        drop(map);
        if idle {
            self.settle(device, begun);
        }
    }

    /// Ends the transfer once no further file follows.
    fn settle(self: &Arc<Self>, device: &str, begun: u64) {
        let (inbox, device) = (self.clone(), device.to_string());
        let complete = self.lock().get(&device).is_some_and(|t| complete(&t.progress));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(if complete { 700 } else { 60_000 })).await;
            let mut map = inbox.lock();
            let Some(t) = map.get(&device).filter(|t| t.active == 0 && t.begun == begun) else { return };
            if complete == self::complete(&t.progress) {
                emit(t.progress.end(if complete { "done" } else { "waiting" }, t.got, &t.last));
                map.remove(&device);
            }
        });
    }

    /// `receiveFile`, with its progress. [resumes]: the sender comes back for what is missing.
    pub async fn receive(
        self: Arc<Self>,
        link: Link,
        device_name: String,
        resumes: bool,
        np: NetworkPacket,
        payload: Option<IncomingPayload>,
        dir: PathBuf,
    ) {
        let id = link.device_id.clone();
        let name = np.get_string("filename", "");
        let offset = np.get_long("offset", 0).max(0);
        let size = np.payload_size().max(0).saturating_add(offset);
        let folder = dir.join(crate::share::folder_of(&np.get_string("relativePath", "")));
        let part = folder.join(part_name(&id, &np, np.payload_size().saturating_add(offset)));
        let (count, begun) = {
            let mut map = self.lock();
            let t = map.entry(id.clone()).or_insert_with(|| Incoming {
                progress: Progress::new(&id, &device_name, "in"),
                active: 0,
                begun: 0,
                got: 0,
                last: String::new(),
                stopped: None,
            });
            totals(&mut t.progress, &np);
            t.progress.done = np.get_int(KEY_FILE_NUMBER, t.got + 1) - 1;
            t.progress.before = np.get_long(KEY_BYTES_BEFORE, t.progress.before);
            t.progress.file(&name, size, offset as u64);
            t.progress.line(Instant::now());
            t.active += 1;
            t.begun += 1;
            (t.progress.current.clone(), t.begun)
        };
        let result = {
            let keep = resumes && np.has("lastModified");
            let receive = crate::share::receive_file(&id, np, payload, &dir, count, keep);
            tokio::pin!(receive);
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
            loop {
                tokio::select! {
                    r = &mut receive => break Some(r),
                    _ = tick.tick() => if let Some(t) = self.lock().get_mut(&id) {
                        if t.stopped.is_some() {
                            break None;
                        }
                        emit(t.progress.line(Instant::now()));
                    }
                }
            }
        };
        // The sender says why it stopped, but its word can come after the end of the file.
        let broke = matches!(&result, Some(Err(e)) if matches!(e.code, "connection-lost" | "incomplete"));
        for _ in 0..if broke && resumes { 20 } else { 0 } {
            if !link.is_open() || self.lock().get(&id).is_none_or(|t| t.stopped.is_some()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut map = self.lock();
        let Some(t) = map.get_mut(&id) else { return };
        t.active = t.active.saturating_sub(1);
        let how = match result {
            Some(Ok((path, n))) => {
                let path = path.to_string_lossy().into_owned();
                emit(format!("file-received {id} {n} {}", json(&path)));
                t.got += 1;
                t.progress.done += 1;
                t.progress.before = t.progress.before.saturating_add(t.progress.size);
                t.progress.file("", 0, 0);
                t.last = path;
                if t.stopped.is_none() {
                    drop(map);
                    return self.settle(&id, begun);
                }
                "canceled"
            }
            r => match (t.stopped, r) {
                (Some((code, by_sender)), _) => {
                    // The file may have broken off, and been kept, before the word came.
                    let _ = std::fs::remove_file(&part);
                    if !by_sender {
                        link.send(&cancel_packet(false, code));
                    } else if code != "canceled" {
                        emit(Failure::fixed(code, "the sender stopped").file_event("file-failed", &id, &name));
                    }
                    if code == "canceled" { code } else { "failed" }
                }
                (None, Some(Err(_))) if broke && resumes => "waiting",
                (None, e) => {
                    let e = e.and_then(Result::err).unwrap_or(Failure::fixed("canceled", "canceled"));
                    emit(e.file_event("file-failed", &id, &name));
                    link.send(&cancel_packet(false, e.code));
                    "failed"
                }
            },
        };
        emit(t.progress.end(how, t.got, if t.last.is_empty() { &name } else { &t.last }));
        if t.active == 0 {
            map.remove(&id);
        }
    }
}

fn totals(p: &mut Progress, np: &NetworkPacket) {
    p.all = np.get_int(KEY_NUMBER_OF_FILES, 1).max(1);
    p.total = np.get_long(KEY_TOTAL_PAYLOAD_SIZE, np.payload_size());
    p.counting = np.get_boolean(KEY_COUNTING, false);
}

fn complete(p: &Progress) -> bool {
    p.done >= p.all && !p.counting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_bytes_or_files_and_never_goes_back() {
        let start = Instant::now();
        let mut p = Progress::new("d", "My \"PC\"", "out");
        (p.all, p.total) = (2, 1000);
        p.file("a.txt", 400, 0);
        p.current.store(200, Ordering::Relaxed);
        assert_eq!(p.line(start), r#"transfer d out 0 2 20 200 1000 0 "a.txt" "My \"PC\"""#);
        p.current.store(400, Ordering::Relaxed);
        assert!(p.line(start + Duration::from_secs(1)).starts_with("transfer d out 0 2 40 400 1000 200 "));
        // Ten files turn up, sizes unknown: 1.5 of 10 would be less than it already said.
        (p.done, p.before, p.all, p.counting) = (1, 400, 10, true);
        p.file("b.txt", 600, 0);
        p.current.store(300, Ordering::Relaxed);
        assert!(p.line(start).starts_with("transfer d out 1 10 40 700 1000 "));
        assert_eq!(p.end("done", 2, "b"), r#"transfer-end d out done 2 "b" "My \"PC\"""#);
    }

    #[tokio::test]
    async fn offers_only_what_it_has() {
        let dir = std::env::temp_dir().join(format!("klink-offset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ask = NetworkPacket::new(PACKET_TYPE_RESUME);
        ask.set_string("filename", "a.bin");
        ask.set_long("size", 10);
        ask.set_long("lastModified", 5);
        assert_eq!(offset_packet("d", &ask, &dir).await.get_long("offset", 0), 0);
        std::fs::write(dir.join(part_name("d", &ask, 10)), b"1234").unwrap();
        let np = offset_packet("d", &ask, &dir).await;
        assert_eq!(np.get_long("offset", 0), 4);
        std::fs::write(dir.join("whole"), b"1234567890").unwrap();
        let mut whole = tokio::fs::File::open(dir.join("whole")).await.unwrap();
        assert_eq!(tail(&mut whole, 4).await.unwrap(), np.get_string("tail", ""));
        assert_ne!(tail(&mut whole, 5).await.unwrap(), np.get_string("tail", ""));
        // Another device, or a file changed since, starts anew.
        assert_eq!(offset_packet("e", &ask, &dir).await.get_long("offset", 0), 0);
        ask.set_long("lastModified", 6);
        assert_eq!(offset_packet("d", &ask, &dir).await.get_long("offset", 0), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
