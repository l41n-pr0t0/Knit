//! Which slide or page is on the screen, its notes, pictures of them, and going to one (ADR-081).
//!
//! LibreOffice (Impress and Writer) tells it through its own interface (`slides_lo.py`), Okular
//! over D-Bus, and DeckCraft over its control port: JSON lines on 127.0.0.1, which it opens when
//! started with `DECKCRAFT_CONTROL_PORT=7979`. Nothing is asked until a phone's presentation
//! screen is open (`watch`). Any other program is followed through its file (`deckfile.rs`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use klink_protocol::NetworkPacket;
use serde_json::{Value, json};

use crate::deckfile::{self, Opened};
use crate::more::{Local, LocalMsg, Out, Plugin, Target};

/// Phone to computer: `action` watch, unwatch, files, start, or with `slide`: go and picture (from 1),
/// step (1 or -1) and open (which of the files, from 0).
pub const REQUEST: &str = "kdeconnect.klink.slides.request";
/// Computer to phone: `slide` of `count` (0: nothing is open), `title`, `notes`, `next` (0: the last
/// one), and `pages` for a document, which has no show; or `files`, names to choose from as
/// JSON; or `picture`, a slide's number, with a PNG of it as payload.
pub const SLIDES: &str = "kdeconnect.klink.slides";

const PORT: u16 = 7979;
/// How often the show is asked where it is; one answer takes a few milliseconds.
const EVERY: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_secs(2);
const ANSWER: Duration = Duration::from_secs(3);
/// More than any reply: a slide's picture is well under 10 MB.
const MAX_REPLY: u64 = 32 << 20;

#[derive(Debug, PartialEq)]
enum Ask {
    /// Start the show, full screen.
    Start,
    /// Next (1) or previous (-1) was pressed; the key itself went its own way.
    Step(i32),
    Go(usize),
    Picture(usize),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Place {
    pub slide: usize,
    pub count: usize,
    pub next: usize,
    pub pages: bool,
    pub title: String,
    pub notes: String,
}

/// A slide or page (from 0), after how likely it is the one people look at: a running show, then
/// the document in front, then any.
pub type At = (u8, usize);

/// What can show slides or pages. `None` when it was closed or does not answer.
pub trait Program: Send {
    fn at(&mut self) -> Option<Option<At>>;
    fn place(&mut self, at: At) -> Option<Place>;
    fn go(&mut self, n: usize) -> Option<()>;
    fn picture(&mut self, n: usize) -> Option<Vec<u8>>;
    /// For one that cannot tell by itself.
    fn step(&mut self, _by: i32) {}
    fn start(&mut self) {
        deckfile::press("", F5);
    }
}

/// The protocol's number for the key that starts a show in most programs.
pub const F5: i32 = 25;

enum News {
    Place(String, Place),
    Picture(String, usize, PathBuf),
}

/// A program with slides: DeckCraft's control port, or the script that speaks the same for
/// LibreOffice.
struct Deck {
    from: Box<dyn BufRead + Send>,
    to: Box<dyn Write + Send>,
    script: Option<Child>,
    asked: u64,
}

impl Drop for Deck {
    fn drop(&mut self) {
        if let Some(script) = &mut self.script {
            let _ = script.kill();
            let _ = script.wait();
        }
    }
}

impl Deck {
    fn open(port: u16) -> Option<Deck> {
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let s = TcpStream::connect_timeout(&at, Duration::from_millis(300)).ok()?;
        s.set_read_timeout(Some(ANSWER)).ok()?;
        s.set_write_timeout(Some(ANSWER)).ok()?;
        let to = Box::new(s.try_clone().ok()?);
        Some(Deck { from: Box::new(BufReader::new(s)), to, script: None, asked: 0 })
    }

    /// shortcut: LibreOffice from Flatpak or Snap is not reached, as its pipe stays in its sandbox.
    #[cfg(target_os = "linux")]
    fn libreoffice() -> Option<Deck> {
        use std::process::{Command, Stdio};
        let running = Command::new("pgrep").args(["-x", "soffice.bin"]).stdout(Stdio::null()).status();
        if deckfile::READING.load(std::sync::atomic::Ordering::Relaxed) || !running.is_ok_and(|s| s.success()) {
            return None;
        }
        let mut script = Command::new("python3")
            .args(["-c", include_str!("slides_lo.py")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let (to, from) = (script.stdin.take()?, script.stdout.take()?);
        Some(Deck { from: Box::new(BufReader::new(from)), to: Box::new(to), script: Some(script), asked: 0 })
    }
    #[cfg(not(target_os = "linux"))]
    fn libreoffice() -> Option<Deck> {
        None
    }

    /// `None` when the connection is of no use any more.
    fn ask(&mut self, method: &str, params: Value) -> Option<Value> {
        self.asked += 1;
        let line = format!("{}\n", json!({"id": self.asked, "method": method, "params": params}));
        self.to.write_all(line.as_bytes()).and_then(|()| self.to.flush()).ok()?;
        let mut reply = String::new();
        (&mut self.from).take(MAX_REPLY).read_line(&mut reply).ok()?;
        let mut reply: Value = serde_json::from_str(&reply).ok()?;
        (reply["id"] == self.asked && reply["ok"] == true).then(|| reply["result"].take())
    }
}

impl Program for Deck {
    fn at(&mut self) -> Option<Option<At>> {
        let ui = self.ask("ui.inspect", json!({}))?;
        let n = |v: &Value| v.as_u64().map(|n| n as usize);
        // Pages come from LibreOffice Writer only.
        let page = n(&ui["page"]).map(|p| (if ui["front"] == true { 1 } else { 3 }, p));
        Some(n(&ui["showing"]["slide"]).map(|s| (0, s)).or(page))
    }

    fn place(&mut self, at: At) -> Option<Place> {
        let doc = self.ask("document.inspect", json!({}))?;
        place(&doc, at.1).map(|p| Place { pages: at.0 > 0, ..p })
    }

    /// Typed as a number and Enter, which goes there without starting the show again.
    fn go(&mut self, n: usize) -> Option<()> {
        for digit in n.to_string().chars() {
            self.ask("ui.key", json!({"key": digit.to_string()}))?;
        }
        self.ask("ui.key", json!({"key": "Enter"})).map(|_| ())
    }

    fn picture(&mut self, n: usize) -> Option<Vec<u8>> {
        use base64::Engine;
        let r = self.ask("ui.render", json!({"slide": n.checked_sub(1)?, "scale": 0.75}))?;
        base64::engine::general_purpose::STANDARD.decode(r["png"].as_str()?).ok()
    }
}

/// Okular, for PDFs. shortcut: the first tab of the first window; follow the one in front when
/// people present with several open.
#[cfg(target_os = "linux")]
struct Okular {
    bus: zbus::Connection,
    name: String,
    runtime: tokio::runtime::Handle,
}

#[cfg(target_os = "linux")]
impl Okular {
    fn open(runtime: &tokio::runtime::Handle) -> Option<Okular> {
        let wait = async {
            let bus = zbus::Connection::session().await.ok()?;
            let names = zbus::fdo::DBusProxy::new(&bus).await.ok()?.list_names().await.ok()?;
            let name = names.iter().find(|n| n.starts_with("org.kde.okular"))?.to_string();
            Some((bus, name))
        };
        let (bus, name) = runtime.block_on(async { tokio::time::timeout(ANSWER, wait).await.ok() })??;
        Some(Okular { bus, name, runtime: runtime.clone() })
    }

    fn ask<B, R>(&self, method: &str, body: &B) -> Option<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        let call = self.bus.call_method(Some(&*self.name), "/okular", Some("org.kde.okular"), method, body);
        let reply = self.runtime.block_on(async { tokio::time::timeout(ANSWER, call).await.ok() })?.ok()?;
        reply.body().deserialize().ok()
    }
}

#[cfg(target_os = "linux")]
impl Program for Okular {
    fn at(&mut self) -> Option<Option<At>> {
        // 0 while nothing is open in it.
        let page: u32 = self.ask("currentPage", &())?;
        Some((page > 0).then(|| (2, page as usize - 1)))
    }
    fn place(&mut self, at: At) -> Option<Place> {
        let (slide, count) = (at.1 + 1, self.ask::<_, u32>("pages", &())? as usize);
        let next = if slide < count { slide + 1 } else { 0 };
        Some(Place { slide, count, next, pages: true, ..Place::default() })
    }
    fn go(&mut self, n: usize) -> Option<()> {
        self.ask("goToPage", &(n as u32))
    }
    fn picture(&mut self, n: usize) -> Option<Vec<u8>> {
        let file: String = self.ask("currentDocument", &())?;
        // Fails for what is not a PDF, and is then left out.
        deckfile::page_png(file.as_ref(), n)
    }
    fn start(&mut self) {
        deckfile::press("ctrl shift p", 0);
    }
}

/// What `document.inspect` says about the slide at [at] (from 0).
fn place(doc: &Value, at: usize) -> Option<Place> {
    let slides = doc["slides"].as_array()?;
    let text = |k: &str| slides.get(at).and_then(|s| s[k].as_str()).unwrap_or_default().trim().to_string();
    let next = slides.iter().enumerate().skip(at + 1).find(|(_, s)| s["hidden"] != true);
    (at < slides.len()).then(|| Place {
        slide: at + 1,
        count: slides.len(),
        next: next.map_or(0, |(i, _)| i + 1),
        title: text("title"),
        notes: text("notes"),
        pages: false,
    })
}

/// Follows the slides until the phone stops watching, which closes [asks]. [open] tries one of the
/// ways to them: three programs that answer, then the file itself.
fn watch(
    open: &dyn Fn(usize) -> Option<Box<dyn Program>>,
    device: &str,
    asks: &Receiver<Ask>,
    news: &dyn Fn(News) -> bool,
) {
    let (mut programs, mut tried, mut pictures) = ([None, None, None, None], None::<Instant>, 0);
    let mut told = Place::default();
    // Told even without slides: the phone then knows that this computer has the rest of it too.
    let mut greeted = false;
    // The program people look at, and where it is.
    let mut now = None::<(At, usize)>;
    loop {
        let ask = match asks.recv_timeout(EVERY) {
            Ok(a) => Some(a),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // A running show is not disturbed by looking for others.
        if now.is_none_or(|(at, _)| at.0 > 0) && tried.is_none_or(|t| t.elapsed() > RETRY) {
            tried = Some(Instant::now());
            for (i, program) in programs.iter_mut().enumerate().filter(|(_, p)| p.is_none()) {
                *program = open(i);
            }
        }
        if ask == Some(Ask::Start) && now.is_none() {
            deckfile::press("", F5);
        }
        if let Some(program) = now.and_then(|(_, i)| programs[i].as_mut()) {
            match ask {
                // One that fails is noticed below.
                Some(Ask::Start) => program.start(),
                Some(Ask::Step(by)) => program.step(by),
                Some(Ask::Go(n)) => {
                    program.go(n.clamp(1, told.count));
                }
                Some(Ask::Picture(n)) if (1..=told.count).contains(&n) => {
                    if let Some(png) = program.picture(n) {
                        // One of a few names, as the last one may still be on its way.
                        pictures = (pictures + 1) % 8;
                        let dir = std::env::var_os("XDG_RUNTIME_DIR")
                            .map_or_else(std::env::temp_dir, PathBuf::from);
                        let path = dir.join(format!("knit-slide-{pictures}.png"));
                        if std::fs::write(&path, png).is_ok() {
                            news(News::Picture(device.into(), n, path));
                        }
                    }
                }
                _ => {}
            }
        }
        let mut best = None;
        for (i, program) in programs.iter_mut().enumerate() {
            match program.as_mut().map(|p| p.at()) {
                Some(Some(Some(at))) => best = Some(best.map_or((at, i), |b: (At, usize)| if (at.0, i) < (b.0.0, b.1) { (at, i) } else { b })),
                Some(None) => *program = None,
                _ => {}
            }
        }
        if best == now && greeted {
            continue;
        }
        let place = best.and_then(|(at, i)| programs[i].as_mut()?.place(at));
        now = best.filter(|_| place.is_some());
        let place = place.unwrap_or_default();
        if place != told || !greeted {
            (told, greeted) = (place, true);
            if !news(News::Place(device.into(), told.clone())) {
                return;
            }
        }
    }
}

/// The computer with the slides.
#[derive(Default)]
pub struct Slides {
    local: Option<Local>,
    /// By device; dropping one ends its thread.
    watching: HashMap<String, Sender<Ask>>,
    /// The file picked on a phone, in place of the one a program has open.
    chosen: Arc<Mutex<Option<PathBuf>>>,
    offered: Vec<PathBuf>,
}

impl Plugin for Slides {
    fn incoming(&self) -> &'static [&'static str] {
        &[REQUEST]
    }
    fn outgoing(&self) -> &'static [&'static str] {
        &[SLIDES]
    }
    fn start(&mut self, local: Local) {
        self.local = Some(local);
    }
    fn unloaded(&mut self, device: &str) {
        self.watching.remove(device);
    }
    fn local(&mut self, msg: LocalMsg) -> Out {
        let Ok(news) = msg.downcast::<News>() else { return Out::default() };
        let mut np = NetworkPacket::new(SLIDES);
        match *news {
            News::Place(device, p) => {
                for (k, v) in [("slide", p.slide), ("count", p.count), ("next", p.next)] {
                    np.set_int(k, v as i32);
                }
                np.set_boolean("pages", p.pages);
                np.set_string("title", &p.title);
                np.set_string("notes", &p.notes);
                Out { device: Some(device), send: vec![np], ..Out::default() }
            }
            News::Picture(device, n, path) => {
                np.set_int("picture", n as i32);
                Out { device: Some(device), files: vec![(np, path)], ..Out::default() }
            }
        }
    }
    fn packet(&mut self, device: &str, np: &NetworkPacket) -> Out {
        let slide = np.get_int("slide", 0).max(0) as usize;
        let ask = match np.get_string("action", "").as_str() {
            "watch" => {
                let Some(local) = self.local.clone() else { return Out::default() };
                let (tx, rx) = channel();
                self.watching.insert(device.into(), tx);
                let device = device.to_string();
                let port = std::env::var("DECKCRAFT_CONTROL_PORT").ok().and_then(|p| p.parse().ok());
                let chosen = self.chosen.clone();
                #[cfg(target_os = "linux")]
                let runtime = tokio::runtime::Handle::current();
                std::thread::spawn(move || {
                    let open = |i| -> Option<Box<dyn Program>> {
                        Some(match i {
                            0 => Box::new(Deck::open(port.unwrap_or(PORT))?),
                            1 => Box::new(Deck::libreoffice()?),
                            #[cfg(target_os = "linux")]
                            2 => Box::new(Okular::open(&runtime)?),
                            3 => Box::new(Opened::open(
                                &chosen,
                                #[cfg(target_os = "linux")]
                                &runtime,
                            )?),
                            _ => return None,
                        })
                    };
                    watch(&open, &device, &rx, &|n| local.send(n));
                });
                return Out::default();
            }
            "unwatch" => {
                self.watching.remove(device);
                return Out::default();
            }
            "files" => {
                self.offered = deckfile::files();
                let names: Vec<_> =
                    self.offered.iter().filter_map(|p| Some(p.file_name()?.to_string_lossy())).collect();
                let mut np = NetworkPacket::new(SLIDES);
                np.set_string("files", &json!(names).to_string());
                return Out::send(np);
            }
            "open" => {
                if let Some(path) = self.offered.get(slide) {
                    *self.chosen.lock().unwrap() = Some(path.clone());
                }
                return Out::default();
            }
            "start" => Ask::Start,
            "step" => Ask::Step(np.get_int("slide", 0).signum()),
            "go" => Ask::Go(slide),
            "picture" => Ask::Picture(slide),
            _ => return Out::default(),
        };
        if let Some(tx) = self.watching.get(device) {
            let _ = tx.send(ask);
        }
        Out::default()
    }
    fn command(&mut self, _: &str, _: &str) -> Option<Result<(Target, Out), String>> {
        None
    }
    fn usage(&self) -> &'static [&'static str] {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A stand-in for DeckCraft: three slides, the second one hidden.
    fn deck() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let (mut out, mut typed, mut at) = (s.try_clone().unwrap(), String::new(), 0);
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { return };
                let q: Value = serde_json::from_str(&line).unwrap();
                let result = match q["method"].as_str().unwrap() {
                    "ui.inspect" => json!({"showing": {"slide": at}}),
                    "document.inspect" => json!({"slides": [
                        {"title": "One", "notes": " Say hello\n", "hidden": false},
                        {"title": "Two", "notes": "", "hidden": true},
                        {"title": "Three", "notes": "", "hidden": false}]}),
                    "ui.key" if q["params"]["key"] == "Enter" => {
                        at = typed.parse::<usize>().unwrap() - 1;
                        json!({})
                    }
                    "ui.key" => {
                        typed = q["params"]["key"].as_str().unwrap().into();
                        json!({})
                    }
                    "ui.render" => json!({"png": "aGk="}),
                    m => panic!("{m}"),
                };
                writeln!(out, "{}", json!({"id": q["id"], "ok": true, "result": result})).unwrap();
            }
        });
        port
    }

    #[test]
    fn follows_the_show_and_goes_to_a_slide() {
        let port = deck();
        let ((ask, asks), (tx, news)) = (channel(), channel());
        let thread = std::thread::spawn(move || {
            let open = |i| -> Option<Box<dyn Program>> {
                if i == 0 { Some(Box::new(Deck::open(port)?)) } else { None }
            };
            watch(&open, "dev", &asks, &|n| tx.send(n).is_ok());
        });
        let next = || news.recv_timeout(Duration::from_secs(5)).unwrap();
        let News::Place(_, p) = next() else { panic!() };
        let first = Place {
            slide: 1,
            count: 3,
            next: 3,
            pages: false,
            title: "One".into(),
            notes: "Say hello".into(),
        };
        assert_eq!(p, first);
        ask.send(Ask::Picture(3)).unwrap();
        let News::Picture(_, 3, path) = next() else { panic!() };
        assert_eq!(std::fs::read(path).unwrap(), b"hi");
        ask.send(Ask::Picture(9)).unwrap(); // not a slide
        ask.send(Ask::Go(99)).unwrap(); // the last one
        let News::Place(_, p) = next() else { panic!() };
        assert_eq!((p.slide, p.next, p.title.as_str()), (3, 0, "Three"));
        drop(ask);
        thread.join().unwrap();
    }

    /// With the real program open: `SLIDES=0 cargo test slides::tests::live -- --ignored --nocapture`
    /// (0 DeckCraft, 1 LibreOffice, 2 Okular).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn live() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let handle = runtime.handle().clone();
        let which: usize = std::env::var("SLIDES").unwrap().parse().unwrap();
        let ((ask, asks), (tx, news)) = (channel(), channel());
        std::thread::spawn(move || {
            let open = |i| -> Option<Box<dyn Program>> {
                match i {
                    _ if i != which => None,
                    0 => Some(Box::new(Deck::open(PORT)?)),
                    1 => Some(Box::new(Deck::libreoffice()?)),
                    _ => Some(Box::new(Okular::open(&handle)?)),
                }
            };
            watch(&open, "dev", &asks, &|n| tx.send(n).is_ok());
        });
        let place = || loop {
            if let News::Place(_, p) = news.recv_timeout(Duration::from_secs(12)).unwrap() {
                println!("{p:?}");
                break p;
            }
        };
        assert!(place().count >= 3);
        ask.send(Ask::Go(3)).unwrap();
        assert_eq!(place().slide, 3);
        ask.send(Ask::Picture(2)).unwrap();
        match news.recv_timeout(Duration::from_secs(5)) {
            Ok(News::Picture(_, n, path)) => println!("picture {n} {}", std::fs::read(path).unwrap().len()),
            _ => println!("no picture"),
        }
    }
}
