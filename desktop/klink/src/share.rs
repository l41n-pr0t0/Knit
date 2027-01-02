// SPDX-FileCopyrightText: 2014 Albert Vaca Cintora <albertvaka@gmail.com>
// SPDX-FileCopyrightText: 2018 Erik Duisters <e.duisters1@gmail.com>
// SPDX-FileCopyrightText: 2019 Erik Duisters <e.duisters1@gmail.com>
// SPDX-FileCopyrightText: 2026 Albert Vaca Cintora <albertvaka@gmail.com>
// SPDX-FileCopyrightText: 2026 l41n-pr0t0
// SPDX-License-Identifier: GPL-2.0-only OR GPL-3.0-only
// Ported to Rust from KDE Connect, and changed, for Knit since December 2026.

//! Port of `SharePlugin` with `CompositeUploadFileJob` and `CompositeReceiveFileJob` reduced to
//! a client without notifications: text, URLs and files both ways. Which branch a packet takes,
//! the batch rule and the received file's name are in `klink_protocol::share`.

use crate::core::emit;
use crate::failure::Failure;
use crate::queue::What;
use crate::transfer::{self, Progress};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use klink_protocol::share::{
    self, KEY_NUMBER_OF_FILES, KEY_TOTAL_PAYLOAD_SIZE, Kind, PACKET_TYPE_SHARE_REQUEST,
    PACKET_TYPE_SHARE_REQUEST_UPDATE,
};
use klink_protocol::{NetworkPacket, Payload};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::lan::Link;

pub fn text_packet(text: &str) -> NetworkPacket {
    let mut np = NetworkPacket::new(PACKET_TYPE_SHARE_REQUEST);
    np.set_string("text", text);
    np
}

pub fn url_packet(url: &str) -> NetworkPacket {
    let mut np = NetworkPacket::new(PACKET_TYPE_SHARE_REQUEST);
    np.set_string("url", url);
    np
}

fn millis(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok())
}

/// `FilesHelper.uriToNetworkPacket` for a `file://` path: name, last modified time and a
/// payload of the file's length.
async fn file_packet(path: &Path, folder: &str) -> io::Result<(NetworkPacket, tokio::fs::File)> {
    let file = tokio::fs::File::open(path).await?;
    let meta = file.metadata().await?;
    let mut np = NetworkPacket::new(PACKET_TYPE_SHARE_REQUEST);
    np.set_string("filename", &name_of(path));
    if let Some(ms) = meta.modified().ok().and_then(millis) {
        np.set_long("lastModified", ms);
    }
    if !folder.is_empty() {
        np.set_string("relativePath", folder);
    }
    np.payload = Some(Payload { payload_size: i64::try_from(meta.len()).unwrap_or(-1) });
    Ok((np, file))
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Something to send, with its id when it was in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: Option<u64>,
    pub what: What,
}

/// What the core tells a running job.
pub enum Msg {
    Add(Vec<Entry>),
    /// So many more files follow (fewer, when negative): the job waits for them.
    Expect(i32),
    /// The other side has this much of the file asked about, ending in `tail`.
    Offset { ask: i64, offset: u64, tail: String },
    /// `by_peer`: the receiver stopped it.
    Stop { code: &'static str, by_peer: bool },
}

enum Step {
    Sent,
    Lost,
    Stopped(&'static str, bool),
}

/// Smaller files start anew: asking would take longer.
const RESUME_FROM: i64 = 1024 * 1024;

/// `CompositeUploadFileJob`: one per device while it runs. Files are sent one by one, each
/// packet carrying the batch totals as they stand, and the next only once the previous payload
/// went through. Files added while it runs join it, announced by a `share.request.update`.
pub struct UploadJob<F: Fn(u64, bool)> {
    link: Link,
    rx: mpsc::UnboundedReceiver<Msg>,
    /// The other side answers [transfer::PACKET_TYPE_RESUME] and [transfer::PACKET_TYPE_CANCEL].
    resumes: bool,
    /// Told when a queued item is through (true) or given up.
    finished: F,
    waiting: VecDeque<(Entry, i64)>,
    added: i32,
    expected: i32,
    progress: Progress,
    asked: i64,
    running: bool,
}

impl<F: Fn(u64, bool)> UploadJob<F> {
    pub fn new(
        link: Link,
        device_name: &str,
        resumes: bool,
        rx: mpsc::UnboundedReceiver<Msg>,
        finished: F,
    ) -> Self {
        let progress = Progress::new(&link.device_id, device_name, "out");
        UploadJob {
            link,
            rx,
            resumes,
            finished,
            waiting: VecDeque::new(),
            added: 0,
            expected: 0,
            progress,
            asked: 0,
            running: false,
        }
    }

    /// Takes a message in; returns why to stop, if it says so.
    fn take(&mut self, msg: Msg) -> Option<Step> {
        match msg {
            Msg::Stop { code, by_peer } => return Some(Step::Stopped(code, by_peer)),
            Msg::Offset { .. } => return None, // too late
            Msg::Expect(n) => self.expected = self.expected.saturating_add(n).max(0),
            Msg::Add(entries) => {
                for entry in entries {
                    self.add(entry);
                }
            }
        }
        self.progress.all = self.added.saturating_add(self.expected);
        self.progress.counting = self.expected > 0;
        if self.running && self.progress.all > 0 {
            let mut np = NetworkPacket::new(PACKET_TYPE_SHARE_REQUEST_UPDATE);
            self.totals(&mut np);
            self.link.send(&np);
        }
        None
    }

    fn totals(&self, np: &mut NetworkPacket) {
        np.set_int(KEY_NUMBER_OF_FILES, self.progress.all);
        np.set_long(KEY_TOTAL_PAYLOAD_SIZE, self.progress.total);
        if self.progress.counting {
            np.set_boolean(transfer::KEY_COUNTING, true);
        }
    }

    /// A folder becomes its files. One that cannot be read is left out, as
    /// `uriToNetworkPacket` returning null is, and the user is told.
    fn add(&mut self, Entry { id, what }: Entry) {
        let files = match &what {
            What::Text(_) | What::Url(_) => return self.waiting.push_back((Entry { id, what }, 0)),
            What::File(path) => expand(path),
            What::Inside(path, folder) => vec![(path.clone(), folder.clone())],
        };
        self.expected = (self.expected - 1).max(0);
        let mut any = false;
        for (path, folder) in files {
            match std::fs::File::open(&path).and_then(|f| f.metadata()) {
                Ok(meta) => {
                    let size = i64::try_from(meta.len()).unwrap_or(0);
                    self.added += 1;
                    self.progress.total = self.progress.total.saturating_add(size);
                    self.waiting.push_back((Entry { id, what: What::Inside(path, folder) }, size));
                    any = true;
                }
                Err(e) => {
                    let e = Failure::new("unreadable", e);
                    emit(e.file_event("send-failed", &self.link.device_id, &name_of(&path)));
                }
            }
        }
        if let Some(id) = id.filter(|_| !any) {
            (self.finished)(id, false);
        }
    }

    /// The bytes the other side already has of this file, if they are the same ones.
    async fn offset(&mut self, np: &NetworkPacket, file: &mut tokio::fs::File) -> Result<u64, Step> {
        if !self.resumes || np.payload_size() < RESUME_FROM || !np.has("lastModified") {
            return Ok(0);
        }
        self.asked += 1;
        let mut ask = NetworkPacket::new(transfer::PACKET_TYPE_RESUME);
        for key in ["filename", "relativePath"] {
            ask.set_string(key, &np.get_string(key, ""));
        }
        ask.set_long("lastModified", np.get_long("lastModified", -1));
        ask.set_long("size", np.payload_size());
        ask.set_long("ask", self.asked);
        self.link.send(&ask);
        let until = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Ok(Some(msg)) = tokio::time::timeout_at(until, self.rx.recv()).await {
            match msg {
                Msg::Offset { ask, offset, tail } if ask == self.asked => {
                    let fits = offset > 0 && i64::try_from(offset).is_ok_and(|n| n <= np.payload_size());
                    let same = fits && transfer::tail(file, offset).await.is_ok_and(|t| t == tail);
                    return Ok(if same { offset } else { 0 });
                }
                msg => {
                    if let Some(stop) = self.take(msg) {
                        return Err(stop);
                    }
                }
            }
        }
        Ok(0)
    }

    async fn send_file(&mut self, path: &Path, folder: &str, size: i64) -> Result<Step, Failure> {
        let unreadable = |e| Failure::new("unreadable", e);
        let (mut np, mut file) = file_packet(path, folder).await.map_err(unreadable)?;
        // It may have grown since it was added.
        self.progress.total = self.progress.total.saturating_add(np.payload_size() - size);
        let offset = match self.offset(&np, &mut file).await {
            Ok(n) => n,
            Err(stop) => return Ok(stop),
        };
        file.seek(io::SeekFrom::Start(offset)).await.map_err(unreadable)?;
        let whole = np.payload_size();
        self.progress.file(&name_of(path), whole, offset);
        if offset > 0 {
            np.set_long("offset", offset as i64);
            np.payload = Some(Payload { payload_size: whole - offset as i64 });
        }
        self.totals(&mut np);
        np.set_int(transfer::KEY_FILE_NUMBER, self.progress.done + 1);
        np.set_long(transfer::KEY_BYTES_BEFORE, self.progress.before);
        let stop = Arc::new(AtomicBool::new(false));
        let payload = transfer::Counted { inner: file, count: self.progress.current.clone(), stop: stop.clone() };
        let mut sent = self.link.send_with_payload(np, payload);
        let mut tick = tokio::time::interval(transfer::TICK);
        let error = loop {
            tokio::select! {
                r = &mut sent => match r {
                    Ok(Ok(())) => return Ok(Step::Sent),
                    Ok(Err(e)) => break e,
                    Err(_) => break "link closed".to_string(),
                },
                Some(msg) = self.rx.recv() => if let Some(step) = self.take(msg) {
                    stop.store(true, Ordering::Relaxed);
                    return Ok(step);
                },
                _ = tick.tick() => {
                    if !self.link.is_open() {
                        stop.store(true, Ordering::Relaxed);
                        return Ok(Step::Lost);
                    }
                    emit(self.progress.line(Instant::now()));
                }
            }
        };
        // Was it the connection, or did the other side stop? Either shows within moments.
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        while self.link.is_open() && tokio::time::Instant::now() < until {
            if let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(200), self.rx.recv()).await
                && let Some(step) = self.take(msg)
            {
                return Ok(step);
            }
        }
        if self.link.is_open() { Err(Failure::new("connection-lost", error)) } else { Ok(Step::Lost) }
    }

    /// Sends [first] and whatever follows. Returns what is left when the connection was lost.
    pub async fn run(mut self, first: Vec<Msg>) -> Vec<Entry> {
        for msg in first {
            self.take(msg);
        }
        self.running = true;
        let device = self.link.device_id.clone();
        let mut last = String::new();
        loop {
            let mut stop = None;
            while let (None, Ok(msg)) = (&stop, self.rx.try_recv()) {
                stop = self.take(msg);
            }
            let next = if stop.is_some() { None } else { self.waiting.pop_front() };
            let mut id = None;
            let step = match (stop, next) {
                (Some(stop), _) => stop,
                (None, None) => {
                    if self.expected > 0 && self.link.is_open() {
                        // The app is still reading the first file: show that something happens.
                        if self.progress.done == 0 && self.progress.name.is_empty() {
                            emit(self.progress.line(Instant::now()));
                        }
                        match tokio::time::timeout(Duration::from_secs(5), self.rx.recv()).await {
                            Ok(Some(msg)) => match self.take(msg) {
                                Some(stop) => stop,
                                None => continue,
                            },
                            Ok(None) => {
                                self.expected = 0;
                                continue;
                            }
                            Err(_) => continue,
                        }
                    } else {
                        // `finished`: refuse new files, but keep any that raced in.
                        self.rx.close();
                        while let Ok(msg) = self.rx.try_recv() {
                            self.take(msg);
                        }
                        if !self.waiting.is_empty() {
                            continue;
                        }
                        if self.progress.done > 0 {
                            let how = if self.expected > 0 { "waiting" } else { "done" };
                            emit(self.progress.end(how, self.progress.done, &last));
                        }
                        return Vec::new();
                    }
                }
                (None, Some((entry, size))) => {
                    id = entry.id;
                    let step = match &entry.what {
                        What::Text(text) => sent_or_lost(self.link.send(&text_packet(text))),
                        What::Url(url) => sent_or_lost(self.link.send(&url_packet(url))),
                        What::File(path) | What::Inside(path, _) => {
                            let folder = if let What::Inside(_, f) = &entry.what { f.as_str() } else { "" };
                            let name = name_of(path);
                            match self.send_file(path, folder, size).await {
                                Ok(Step::Sent) => {
                                    emit(format!("sent file {device} {}", json(&name)));
                                    self.progress.done += 1;
                                    self.progress.before = self.progress.before.saturating_add(self.progress.size);
                                    last = path.to_string_lossy().into_owned();
                                    Step::Sent
                                }
                                Ok(step) => step,
                                // Gone since it was added: the others still go.
                                Err(e) if e.code == "unreadable" => {
                                    emit(e.file_event("send-failed", &device, &name));
                                    self.added -= 1;
                                    self.progress.total = self.progress.total.saturating_sub(size);
                                    self.take(Msg::Expect(0));
                                    Step::Sent
                                }
                                Err(e) => {
                                    emit(e.file_event("send-failed", &device, &name));
                                    Step::Stopped("connection-lost", false)
                                }
                            }
                        }
                    };
                    self.waiting.push_front((entry, size));
                    step
                }
            };
            match step {
                Step::Sent => {
                    self.waiting.pop_front();
                    if let Some(id) = id.filter(|id| self.waiting.iter().all(|(e, _)| e.id != Some(*id))) {
                        (self.finished)(id, true);
                    }
                }
                Step::Lost => {
                    let files = self.added - self.progress.done + self.expected;
                    if files > 0 {
                        emit(self.progress.end("waiting", files, &self.progress.name));
                    }
                    return self.waiting.into_iter().map(|(e, _)| e).collect();
                }
                Step::Stopped(code, by_peer) => {
                    if !by_peer {
                        self.link.send(&transfer::cancel_packet(true, code));
                    } else if code != "canceled" {
                        let e = Failure::new(code, "the other device says so");
                        emit(e.file_event("send-failed", &device, &self.progress.name));
                    }
                    let how = if code == "canceled" { code } else { "failed" };
                    emit(self.progress.end(how, self.progress.done, &last));
                    let mut ids: Vec<u64> = self.waiting.iter().filter_map(|(e, _)| e.id).collect();
                    ids.dedup();
                    for id in ids {
                        (self.finished)(id, false);
                    }
                    // The rest of a batch still being added belongs to what was stopped.
                    while self.expected > 0 {
                        match self.rx.recv().await {
                            Some(Msg::Add(more)) => self.expected -= more.len() as i32,
                            Some(Msg::Expect(n)) => self.expected = self.expected.saturating_add(n),
                            Some(_) => {}
                            None => break,
                        }
                    }
                    return Vec::new();
                }
            }
        }
    }
}

fn sent_or_lost(sent: bool) -> Step {
    if sent { Step::Sent } else { Step::Lost }
}

fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A file stays itself; a folder becomes every file under it, each with the folder it sits in
/// (from the shared folder's own name down) as its `relativePath` (ADR-037), so the receiver
/// rebuilds the tree.
fn expand(path: &Path) -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, folder: &str, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                walk(&p, &format!("{folder}/{name}"), out);
            } else if p.is_file() {
                out.push((p, folder.to_string()));
            }
        }
    }
    if !path.is_dir() {
        return vec![(path.to_path_buf(), String::new())];
    }
    let mut out = Vec::new();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    walk(path, &name, &mut out);
    out
}

/// What `onPacketReceived` does with a share packet that is not a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// The text goes to the clipboard.
    Text(String),
    /// The URL is opened.
    Url(String),
    /// `share.request.update`: new totals for the running batch.
    Update {
        number_of_files: i32,
        total_payload_size: i64,
    },
    File,
    Nothing,
}

pub fn classify(np: &NetworkPacket) -> Received {
    match share::received_kind(np) {
        Kind::Update => Received::Update {
            number_of_files: np.get_int(KEY_NUMBER_OF_FILES, -1),
            total_payload_size: np.get_long(KEY_TOTAL_PAYLOAD_SIZE, -1),
        },
        Kind::File => Received::File,
        Kind::Text => Received::Text(np.get_string("text", "")),
        Kind::Url => Received::Url(np.get_string("url", "")),
        Kind::Nothing => Received::Nothing,
    }
}

/// `receiveFile`'s read loop. KDE Connect desktop closes the payload socket without a TLS
/// close_notify, which the JVM reads as the end of the stream; rustls reports it as an
/// unexpected EOF, so that ends the stream here too. The size check catches a short payload.
pub(crate) async fn copy_until_closed<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    input: &mut R,
    out: &mut W,
) -> io::Result<u64> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = match input.read(&mut buf).await {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(total),
            Err(e) => return Err(e),
        };
        out.write_all(&buf[..n]).await?;
        total += n as u64;
    }
}

/// `CompositeReceiveFileJob` for one file: written under a hidden name in `dir` and, once its
/// size is right, given a free name and its modification time. One that failed is deleted, or with
/// `keep` left for the next try, which sends an `offset`.
pub async fn receive_file(
    device: &str,
    mut np: NetworkPacket,
    payload: Option<Box<dyn AsyncRead + Send + Unpin>>,
    dir: &Path,
    count: Arc<AtomicU64>,
    keep: bool,
) -> Result<(PathBuf, u64), Failure> {
    let _can_add_to_batch = share::receive_file_batch(&mut np);
    let now = millis(SystemTime::now()).unwrap_or(0);
    let filename = np.get_string("filename", &now.to_string());
    let dir = &dir.join(folder_of(&np.get_string("relativePath", "")));
    tokio::fs::create_dir_all(dir).await.map_err(|e| Failure::saving(&e, "cannot-save"))?;
    let offset = u64::try_from(np.get_long("offset", 0)).unwrap_or(0);
    let size = np.payload_size();
    let part = PathPart(
        dir.join(transfer::part_name(device, &np, size.saturating_add(offset as i64))),
        std::cell::Cell::new(false),
    );
    transfer::drop_old_parts(dir, &names_in(dir).await?);
    let saving = |e: io::Error| Failure::saving(&e, "cannot-save");
    let mut out =
        tokio::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&part.0).await.map_err(saving)?;
    if out.metadata().await.map_err(saving)?.len() < offset {
        return Err(Failure::fixed("incomplete", "the first part is gone"));
    }
    out.set_len(offset).await.map_err(saving)?;
    out.seek(io::SeekFrom::Start(offset)).await.map_err(saving)?;
    let mut received = 0;
    if np.has_payload() {
        let input = payload.ok_or(Failure::fixed("connection-lost", "Payload InputStream is null"))?;
        let mut input = transfer::Counted { inner: input, count, stop: Default::default() };
        let copied = copy_until_closed(&mut input, &mut out).await;
        let flushed = out.flush().await;
        // What arrived counts only if it can be kept.
        part.1.set(keep && flushed.is_ok());
        received = copied.map_err(|e| {
            let e = Failure::saving(&e, "connection-lost");
            part.1.set(part.1.get() && e.code == "connection-lost");
            e
        })?;
        flushed.map_err(saving)?;
    }
    if size >= 0 && i64::try_from(received).unwrap_or(i64::MAX) < size {
        return Err(Failure::new("incomplete", format!("Size mismatch: received:{received} bytes, expected: {size} bytes")));
    }
    part.1.set(false);
    let out = out.into_std().await;
    if let Ok(ms) = u64::try_from(np.get_long("lastModified", -1)) {
        let _ = out.set_modified(UNIX_EPOCH + Duration::from_millis(ms));
    }
    drop(out);
    loop {
        let path = dir.join(share::find_valid_non_existing_file_name(&names_in(dir).await?, &filename));
        // Takes the name first, so that two files arriving together cannot replace each other.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(saving(e)),
        }
        if let Err(e) = std::fs::rename(&part.0, &path) {
            let _ = std::fs::remove_file(&path);
            return Err(saving(e));
        }
        return Ok((path, received + offset));
    }
}

/// A partial file, deleted when dropped (a canceled transfer too) unless it is to be kept.
struct PathPart(PathBuf, std::cell::Cell<bool>);

impl Drop for PathPart {
    fn drop(&mut self) {
        if !self.1.get() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

async fn names_in(dir: &Path) -> Result<Vec<String>, Failure> {
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await.map_err(|e| Failure::saving(&e, "cannot-save"))?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

/// Knit's `relativePath` (ADR-037): the folder a shared file came from, such as
/// `Trip/day1`, rebuilt under the download folder. Each part is made a valid file name, and
/// empty, `.` and `..` parts are dropped, so it can never leave the download folder.
pub(crate) fn folder_of(relative: &str) -> PathBuf {
    relative
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "." | ".."))
        .map(|part| share::find_valid_non_existing_file_name(&[], part))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_expands_with_relative_paths() {
        let root = std::env::temp_dir().join(format!("klink-expand-{}", std::process::id()));
        let trip = root.join("Trip");
        std::fs::create_dir_all(trip.join("day1")).unwrap();
        std::fs::write(trip.join("a.jpg"), b"a").unwrap();
        std::fs::write(trip.join("day1/b.jpg"), b"b").unwrap();
        let got: Vec<(String, String)> = expand(&trip)
            .into_iter()
            .map(|(p, f)| (p.file_name().unwrap().to_string_lossy().into_owned(), f))
            .collect();
        assert_eq!(got, [("a.jpg".into(), "Trip".into()), ("b.jpg".into(), "Trip/day1".into())]);
        assert_eq!(expand(&trip.join("a.jpg")), [(trip.join("a.jpg"), String::new())]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn packets_and_kinds() {
        assert_eq!(classify(&text_packet("hi")), Received::Text("hi".into()));
        assert_eq!(classify(&url_packet("https://kde.org")), Received::Url("https://kde.org".into()));
        let np = NetworkPacket::unserialize(
            r#"{"id":1,"type":"kdeconnect.share.request.update","body":{"numberOfFiles":3,"totalPayloadSize":99}}"#,
        )
        .unwrap();
        assert_eq!(classify(&np), Received::Update { number_of_files: 3, total_payload_size: 99 });
    }

    #[tokio::test]
    async fn receives_files_with_free_names_and_checks_size() {
        let dir = std::env::temp_dir().join(format!("klink-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let packet = |name: &str, size: i64| {
            let mut np = NetworkPacket::new(PACKET_TYPE_SHARE_REQUEST);
            np.set_string("filename", name);
            np.set_long("lastModified", 1_000_000_000_000);
            np.payload = Some(Payload { payload_size: size });
            np
        };
        let data: &'static [u8] = b"hello";
        let (p, n) = receive_file("d", packet("../a:b.txt", 5), Some(Box::new(data)), &dir, Default::default(), false).await.unwrap();
        assert_eq!((p.file_name().unwrap().to_str().unwrap(), n), ("a_b.txt", 5));
        let modified = std::fs::metadata(&p).unwrap().modified().unwrap();
        assert_eq!(millis(modified), Some(1_000_000_000_000));
        let (p, _) = receive_file("d", packet("a:b.txt", 5), Some(Box::new(data)), &dir, Default::default(), false).await.unwrap();
        assert_eq!(p.file_name().unwrap(), "a_b (1).txt");
        let err = receive_file("d", packet("short.bin", 9), Some(Box::new(data)), &dir, Default::default(), false).await.unwrap_err();
        assert_eq!(err, Failure::new("incomplete", "Size mismatch: received:5 bytes, expected: 9 bytes"));
        assert!(!dir.join("short.bin").exists());
        // Kept, and continued with the rest.
        let err = receive_file("d", packet("big.bin", 9), Some(Box::new(data)), &dir, Default::default(), true).await;
        assert_eq!(err.unwrap_err().code, "incomplete");
        let mut np = packet("big.bin", 4);
        np.set_long("offset", 5);
        let rest: &'static [u8] = b" all";
        let (p, n) = receive_file("d", np, Some(Box::new(rest)), &dir, Default::default(), true).await.unwrap();
        assert_eq!((std::fs::read(&p).unwrap(), n), (b"hello all".to_vec(), 9));
        let hidden = |d: &Path| std::fs::read_dir(d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('.'));
        assert!(!hidden(&dir), "no partial file is left");
        let mut np = packet("c.txt", 5);
        np.set_string("relativePath", "../Trip/./day:1/");
        let (p, _) = receive_file("d", np, Some(Box::new(data)), &dir, Default::default(), false).await.unwrap();
        assert_eq!(p, dir.join("Trip").join("day_1").join("c.txt"));
        assert_eq!(folder_of("/etc/../..\\x"), PathBuf::from("etc").join("x"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
