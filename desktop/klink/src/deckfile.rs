//! Slides of any program (ADR-084): the file it has open is read here, and the slide on the screen
//! is found by comparing the window in front with the slides. The program itself is not asked.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use klink_protocol::NetworkPacket;
use tiny_skia::Pixmap;

use crate::input;
use crate::slides::{At, F5, Place, Program};

/// While our own LibreOffice reads a file: it is not one to look for slides in.
pub static READING: AtomicBool = AtomicBool::new(false);

/// Presentations before PDFs, which are often something else.
const KINDS: [&str; 7] = ["pptx", "ppt", "ppsx", "odp", "key", "pps", "pdf"];
/// How often the screen is looked at, when the compositor is asked and when a screenshot program is:
/// that costs half a second of one core.
const LOOK: Duration = Duration::from_secs(1);
const LOOK_SLOW: Duration = Duration::from_secs(3);
/// How long a slide may take to change, its transition included.
const SETTLE: Duration = Duration::from_millis(700);
/// shortcut: no slides after this one in a PDF; read them in parts when people present longer ones.
const MOST: &str = "300";
const GRID: (usize, usize) = (32, 18);
/// The mean difference, of 255, up to which the screen shows a slide.
const ALIKE: f32 = 14.0;

type Look = Vec<[f32; 3]>;

#[derive(Default)]
struct Read {
    pdf: PathBuf,
    /// Each slide, tiny, and how wide it is for its height.
    looks: Vec<Look>,
    ratio: f32,
    notes: Vec<String>,
}

pub struct Opened {
    path: PathBuf,
    chosen: Arc<Mutex<Option<PathBuf>>>,
    read: Arc<Mutex<Read>>,
    /// The slide, from 0, and whether it was seen on the screen.
    at: usize,
    showing: bool,
    /// Whether this program goes to a slide by its number.
    numbers: bool,
    look: Instant,
    search: Instant,
    #[cfg(target_os = "linux")]
    kwin: Option<Kwin>,
}

fn kind(path: &Path) -> Option<usize> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    KINDS.iter().position(|k| *k == ext)
}

fn folder() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from).join("knit-slides")
}

/// The presentation some program of this user has open: what it was started with, or holds open.
#[cfg(target_os = "linux")]
fn opened() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let ours = folder();
    let mut best = None;
    for process in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = process.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let dir = process.path();
        let args = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        let held = std::fs::read_dir(dir.join("fd")).into_iter().flatten().flatten();
        let paths = args
            .split(|b| *b == 0)
            .map(|a| PathBuf::from(std::ffi::OsStr::from_bytes(a.strip_prefix(b"file://").unwrap_or(a))))
            .chain(held.filter_map(|f| std::fs::read_link(f.path()).ok()));
        for path in paths {
            let Some(kind) = kind(&path) else { continue };
            // The newest process stands for the one just opened.
            let rank = (kind == KINDS.len() - 1, std::cmp::Reverse(pid));
            if path.is_absolute() && !path.starts_with(&ours) && path.is_file() {
                let newer = best.as_ref().is_none_or(|(r, _)| rank < *r);
                if newer {
                    best = Some((rank, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}
#[cfg(not(target_os = "linux"))]
fn opened() -> Option<PathBuf> {
    None
}

/// The file picked on the phone while it is there, else what is open.
fn wanted(chosen: &Mutex<Option<PathBuf>>) -> Option<PathBuf> {
    chosen.lock().unwrap().clone().filter(|p| p.is_file()).or_else(opened)
}

/// What there is to choose from: the newest presentations and PDFs in the usual folders.
pub fn files() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default());
    let mut found: Vec<_> = ["Downloads", "Documents", "Desktop"]
        .iter()
        .filter_map(|d| std::fs::read_dir(home.join(d)).ok())
        .flat_map(|d| d.flatten())
        .map(|f| f.path())
        .chain(opened())
        .filter(|p| kind(p).is_some())
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.dedup();
    found.into_iter().take(30).map(|(_, p)| p).collect()
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Option<Vec<u8>> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// One page of a PDF as a PNG.
pub fn page_png(pdf: &Path, n: usize) -> Option<Vec<u8>> {
    let n = n.to_string();
    let args = ["-png", "-scale-to", "720", "-f", &n, "-l", &n, "--"].map(std::ffi::OsStr::new);
    run("pdftoppm", &[&args[..], &[pdf.as_os_str()]].concat()).filter(|png| !png.is_empty())
}

/// A copy of [path] as [filter], made by a LibreOffice of our own, apart from the user's.
fn convert(path: &Path, dir: &Path, filter: &str) -> Option<()> {
    let profile = format!("-env:UserInstallation=file://{}", dir.join("profile").display());
    let args = [&*profile, "--headless", "--convert-to", filter, "--outdir"].map(std::ffi::OsStr::new);
    READING.store(true, Ordering::Relaxed);
    let done = run("soffice", &[&args[..], &[dir.as_os_str(), path.as_os_str()]].concat());
    READING.store(false, Ordering::Relaxed);
    done.map(|_| ())
}

fn read(path: &Path, into: &Mutex<Read>) -> Option<()> {
    let changed = std::fs::metadata(path).ok()?.modified().ok()?;
    let mut hash = DefaultHasher::new();
    (path, changed).hash(&mut hash);
    let (all, name) = (folder(), format!("{:x}", hash.finish()));
    let dir = all.join(&name);
    // Only the last file is kept.
    for old in std::fs::read_dir(&all).into_iter().flatten().flatten().filter(|o| *o.file_name() != *name) {
        let _ = std::fs::remove_dir_all(old.path());
    }
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.recursive(true).create(&dir).ok()?;
    let (pdf, notes) = (dir.join("deck.pdf"), dir.join("deck.fodp"));
    let slides = path.extension()?.to_str()?.to_lowercase();
    // A copy, so that the user's file is never locked.
    let copy = dir.join(format!("deck.{slides}"));
    if !pdf.exists() {
        std::fs::copy(path, &copy).ok()?;
        if slides != "pdf" {
            // With the hidden ones, so that a page's number is its slide's.
            let hidden = r#"pdf:impress_pdf_Export:{"ExportHiddenSlides":{"type":"boolean","value":"true"}}"#;
            convert(&copy, &dir, hidden)?;
        }
    }
    let small = dir.join("small");
    let args = ["-png", "-scale-to", "96", "-l", MOST, "--"].map(std::ffi::OsStr::new);
    run("pdftoppm", &[&args[..], &[pdf.as_os_str(), small.as_os_str()]].concat())?;
    let mut pages: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().map(|f| f.path()).collect();
    pages.retain(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("small-")));
    pages.sort(); // pdftoppm pads the numbers
    let pages: Vec<Pixmap> = pages.iter().filter_map(|p| Pixmap::load_png(p).ok()).collect();
    let ratio = pages.first().map(|p| p.width() as f32 / p.height() as f32)?;
    if slides != "pdf" && copy.exists() {
        // Without notes it still has its slides.
        convert(&copy, &dir, "fodp");
        let found = notes_of(&std::fs::read_to_string(&notes).unwrap_or_default());
        let _ = std::fs::write(dir.join("notes.json"), serde_json::to_vec(&found).ok()?);
        let _ = (std::fs::remove_file(&copy), std::fs::remove_file(&notes));
    }
    let found = std::fs::read(dir.join("notes.json")).unwrap_or_default();
    *into.lock().unwrap() = Read {
        pdf,
        looks: pages.iter().map(|p| look(p, (0.0, 0.0, p.width() as f32, p.height() as f32))).collect(),
        ratio,
        notes: serde_json::from_slice(&found).unwrap_or_default(),
    };
    Some(())
}

/// Each slide's notes, from LibreOffice's one-file XML: all text on the notes page, whatever box
/// it is in, but the header, the footer and the numbers.
fn notes_of(xml: &str) -> Vec<String> {
    let body = xml.find("<office:presentation").map_or("", |i| &xml[i..]);
    let re = |r: &str| regex::Regex::new(r).unwrap();
    let extra = re(
        r#"(?s)<draw:frame [^>]*presentation:class="(?:header|footer|date-time|page-number)".*?</draw:frame>|<text:page-number>.*?</text:page-number>"#,
    );
    let (line, tag) = (re(r"(?s)<text:p(?: [^>]*)?>(.*?)</text:p>"), re("<[^>]*>"));
    body.split("<draw:page ")
        .skip(1)
        .map(|page| {
            let notes = page.find("<presentation:notes").map_or("", |i| &page[i..]);
            let notes = extra.replace_all(notes.split("</presentation:notes>").next().unwrap_or_default(), "");
            let lines: Vec<String> = line
                .captures_iter(&notes)
                .map(|l| {
                    let text = l[1].replace("<text:line-break/>", "\n").replace("<text:s/>", " ");
                    let text = tag.replace_all(&text, "");
                    let text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
                    text.replace("&apos;", "'").replace("&amp;", "&")
                })
                .collect();
            lines.join("\n").trim().to_string()
        })
        .collect()
}

/// An area of a picture (x, y, width, height), averaged to [GRID].
fn look(p: &Pixmap, (x, y, w, h): (f32, f32, f32, f32)) -> Look {
    let (stride, data) = (p.width() as usize, p.data());
    let mut out = Vec::with_capacity(GRID.0 * GRID.1);
    for gy in 0..GRID.1 {
        for gx in 0..GRID.0 {
            let part = |at: usize, of: usize, from: f32, size: f32, end: u32| {
                let a = (from + size * at as f32 / of as f32) as usize;
                let b = (from + size * (at + 1) as f32 / of as f32) as usize;
                a.min(end as usize - 1)..b.max(a + 1).min(end as usize)
            };
            let (mut sum, mut n) = ([0u64; 3], 0u64);
            for py in part(gy, GRID.1, y, h, p.height()) {
                for px in part(gx, GRID.0, x, w, p.width()) {
                    let i = (py * stride + px) * 4;
                    (0..3).for_each(|c| sum[c] += u64::from(data[i + c]));
                    n += 1;
                }
            }
            out.push(sum.map(|s| s as f32 / n.max(1) as f32));
        }
    }
    out
}

/// The slide that fills [shot], black bars aside; of ones that look the same, the nearest to [near].
fn seen(shot: &Pixmap, looks: &[Look], ratio: f32, near: usize) -> Option<usize> {
    let (w, h) = (shot.width() as f32, shot.height() as f32);
    let (sw, sh) = if w / h > ratio { (h * ratio, h) } else { (w, w / ratio) };
    let now = look(shot, ((w - sw) / 2.0, (h - sh) / 2.0, sw, sh));
    let far = |l: &Look| {
        let sum: f32 = l.iter().zip(&now).flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs())).sum();
        sum / (now.len() * 3) as f32
    };
    let all: Vec<f32> = looks.iter().map(far).collect();
    let best = all.iter().copied().fold(f32::MAX, f32::min);
    let same = all.iter().enumerate().filter(|(_, d)| **d <= best + 0.5).map(|(i, _)| i);
    same.min_by_key(|i| i.abs_diff(near)).filter(|_| best < ALIKE)
}

/// KWin itself, which hands over the window in front in a few milliseconds.
#[cfg(target_os = "linux")]
struct Kwin {
    bus: zbus::Connection,
    runtime: tokio::runtime::Handle,
}

#[cfg(target_os = "linux")]
impl Kwin {
    fn open(runtime: &tokio::runtime::Handle) -> Option<Kwin> {
        allow();
        let bus = runtime.block_on(zbus::Connection::session()).ok()?;
        Some(Kwin { bus, runtime: runtime.clone() })
    }

    fn shot(&self) -> Option<Pixmap> {
        use std::collections::HashMap;
        use std::io::Read;
        use zbus::zvariant::{Fd, OwnedValue, Value};
        let (mut from, to) = std::io::pipe().ok()?;
        let options: HashMap<&str, Value> =
            ["include-decoration", "include-shadow", "include-cursor", "native-resolution"]
                .map(|k| (k, Value::from(false)))
                .into();
        let reply = {
            let body = (options, Fd::from(&to));
            let call = self.bus.call_method(
                Some("org.kde.KWin.ScreenShot2"),
                "/org/kde/KWin/ScreenShot2",
                Some("org.kde.KWin.ScreenShot2"),
                "CaptureActiveWindow",
                &body,
            );
            self.runtime.block_on(async { tokio::time::timeout(Duration::from_secs(1), call).await }).ok()?.ok()?
        };
        // Ours must be closed for the end of KWin's to be seen.
        drop(to);
        let about: HashMap<String, OwnedValue> = reply.body().deserialize().ok()?;
        let n = |k: &str| about.get(k).and_then(|v| u32::try_from(v).ok());
        let (w, h, stride, format) = (n("width")?, n("height")?, n("stride")? as usize, n("format")?);
        let mut raw = Vec::new();
        from.read_to_end(&mut raw).ok()?;
        // QImage's formats with 8 bits each: blue first, or red first.
        let order = match format {
            4..=6 => [2, 1, 0],
            16..=18 => [0, 1, 2],
            _ => return None,
        };
        if raw.len() < stride * h as usize || stride < w as usize * 4 {
            return None;
        }
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for row in raw.chunks_exact(stride).take(h as usize) {
            rgba.extend(row[..w as usize * 4].chunks_exact(4).flat_map(|p| [p[order[0]], p[order[1]], p[order[2]], 255]));
        }
        Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(w, h)?)
    }
}

/// KWin lets only programs look at windows that say so in a desktop file with their exact path.
#[cfg(target_os = "linux")]
fn allow() {
    let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::var_os("HOME")) else { return };
    let data = std::env::var_os("XDG_DATA_HOME").map_or_else(|| Path::new(&home).join(".local/share"), PathBuf::from);
    let file = data.join("applications/io.github.l41n_pr0t0.klink-slides.desktop");
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Knit slides\nExec={}\nNoDisplay=true\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n",
        exe.display()
    );
    if std::fs::read_to_string(&file).is_ok_and(|old| old == text) {
        return;
    }
    let _ = file.parent().map(std::fs::create_dir_all);
    let _ = std::fs::write(&file, text);
}

/// The window in front, which a slide show fills, on whichever screen it is.
fn shot() -> Option<Pixmap> {
    let path = folder().join("window.png");
    let _ = std::fs::remove_file(&path);
    #[cfg(target_os = "linux")]
    let _ = Command::new("spectacle").args(["-a", "-e", "-S", "-b", "-n", "-o"]).arg(&path).output();
    if !path.exists() {
        crate::overlay::screenshot(&path).ok()?;
    }
    let shot = Pixmap::load_png(&path).ok();
    let _ = std::fs::remove_file(&path);
    shot
}

/// Presses a key as the phone would: text after its modifiers, or one of the protocol's [special]
/// keys.
pub fn press(keys: &str, special: i32) {
    let mut np = NetworkPacket::new(crate::present::PACKET_TYPE_MOUSEPAD_REQUEST);
    for key in keys.split(' ').filter(|k| !k.is_empty()) {
        match key {
            "ctrl" | "shift" => np.set_boolean(key, true),
            text => np.set_string("key", text),
        }
    }
    if special > 0 {
        np.set_int("specialKey", special);
    }
    let _ = input::perform(&input::action(&np));
}
const PAGE_UP: i32 = 8;
const PAGE_DOWN: i32 = 9;
const ENTER: i32 = 12;

impl Opened {
    pub fn open(
        chosen: &Arc<Mutex<Option<PathBuf>>>,
        #[cfg(target_os = "linux")] runtime: &tokio::runtime::Handle,
    ) -> Option<Opened> {
        let path = wanted(chosen)?;
        let into = Arc::new(Mutex::new(Read::default()));
        let (from, to) = (path.clone(), into.clone());
        std::thread::spawn(move || {
            if read(&from, &to).is_none() {
                eprintln!("slides: could not read the open file; LibreOffice and pdftoppm are needed");
                return;
            }
            // Every picture ahead of time, so that none is waited for. Ends when the folder is gone.
            let (pdf, count) = { let r = to.lock().unwrap(); (r.pdf.clone(), r.looks.len()) };
            for n in 1..=count {
                let (part, whole) = (pdf.with_file_name("part"), pdf.with_file_name(format!("{n}.png")));
                if whole.exists() {
                    continue;
                }
                let Some(png) = page_png(&pdf, n) else { return };
                if std::fs::write(&part, png).and_then(|()| std::fs::rename(&part, &whole)).is_err() {
                    return;
                }
            }
        });
        let now = Instant::now();
        Some(Opened {
            path,
            chosen: chosen.clone(),
            read: into,
            at: 0,
            showing: false,
            numbers: true,
            look: now,
            search: now + LOOK_SLOW,
            #[cfg(target_os = "linux")]
            kwin: Kwin::open(runtime),
        })
    }

    fn check(&mut self) {
        #[cfg(target_os = "linux")]
        let quick = self.kwin.as_ref().and_then(Kwin::shot);
        #[cfg(not(target_os = "linux"))]
        let quick = None;
        self.look = Instant::now() + if quick.is_some() { LOOK } else { LOOK_SLOW };
        let Some(shot) = quick.or_else(shot) else { return };
        let read = self.read.lock().unwrap();
        let seen = seen(&shot, &read.looks, read.ratio, self.at);
        self.showing = seen.is_some();
        self.at = seen.unwrap_or(self.at);
    }

    fn walk(&self, to: usize) {
        for _ in 0..self.at.abs_diff(to) {
            press("", if to > self.at { PAGE_DOWN } else { PAGE_UP });
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Looks until [to] is on the screen, for as long as a slide may take to change.
    fn arrived(&mut self, to: usize) -> bool {
        let end = Instant::now() + SETTLE;
        loop {
            self.check();
            if self.at == to || Instant::now() > end {
                return self.at == to;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

impl Program for Opened {
    fn at(&mut self) -> Option<Option<At>> {
        if self.search < Instant::now() {
            self.search = Instant::now() + LOOK_SLOW;
            if wanted(&self.chosen).as_ref() != Some(&self.path) {
                return None;
            }
        }
        if self.read.lock().unwrap().looks.is_empty() {
            return Some(None);
        }
        if self.look < Instant::now() {
            self.check();
        }
        Some(Some((if self.showing { 0 } else { 4 }, self.at)))
    }
    fn place(&mut self, at: At) -> Option<Place> {
        let read = self.read.lock().unwrap();
        let (slide, count) = (at.1 + 1, read.looks.len());
        let notes = read.notes.get(at.1).cloned().unwrap_or_default();
        Some(Place { slide, count, next: if slide < count { slide + 1 } else { 0 }, notes, ..Place::default() })
    }
    /// The number and Enter, which most programs take, and only while the slides are on the
    /// screen: anywhere else they would be typed into something. Then whatever is missing, key by
    /// key, again where a slide's animations took some of them.
    fn go(&mut self, n: usize) -> Option<()> {
        let to = n - 1;
        self.check();
        if self.showing && self.numbers && self.at != to {
            press(&n.to_string(), 0);
            press("", ENTER);
            self.numbers = self.arrived(to);
        }
        for _ in 0..5 {
            if self.at == to {
                break;
            }
            self.walk(to);
            if !self.showing || self.arrived(to) {
                break;
            }
        }
        self.at = to;
        self.look = Instant::now() + SETTLE;
        Some(())
    }
    fn picture(&mut self, n: usize) -> Option<Vec<u8>> {
        let pdf = self.read.lock().unwrap().pdf.clone();
        std::fs::read(pdf.with_file_name(format!("{n}.png"))).ok().or_else(|| page_png(&pdf, n))
    }
    /// A file no program here has open is one in a browser, where F5 alone loads the page again.
    fn start(&mut self) {
        self.check();
        if !self.showing {
            press(if opened().as_ref() == Some(&self.path) { "" } else { "ctrl" }, F5);
        }
        self.look = Instant::now() + SETTLE * 2;
    }
    fn step(&mut self, by: i32) {
        let last = self.read.lock().unwrap().looks.len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by as isize).min(last);
        self.look = Instant::now() + SETTLE;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{Color, Paint, Rect, Transform};

    /// A light slide with a dark box at [x], in a picture with black bars.
    fn slide(w: u32, h: u32, bar: f32, x: f32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(Color::BLACK);
        let (w, h) = (w as f32, h as f32 - 2.0 * bar);
        let mut paint = Paint::default();
        for (c, r) in [(240, (0.0, 0.0, 1.0, 1.0)), (40, (x, 0.3, 0.3, 0.4))] {
            paint.set_color_rgba8(c, c, c, 255);
            let r = Rect::from_xywh(r.0 * w, bar + r.1 * h, r.2 * w, r.3 * h).unwrap();
            p.fill_rect(r, &paint, Transform::identity(), None);
        }
        p
    }

    #[test]
    fn finds_the_slide_on_the_screen() {
        let full = |p: &Pixmap| look(p, (0.0, 0.0, p.width() as f32, p.height() as f32));
        let looks: Vec<_> = [0.1, 0.4, 0.1, 0.6].map(|x| full(&slide(96, 54, 0.0, x))).into();
        // 16:10 screen, 16:9 slides.
        let on = |x| slide(1280, 800, 40.0, x);
        assert_eq!(seen(&on(0.4), &looks, 16.0 / 9.0, 0), Some(1));
        // Two alike: the one nearer to where it was.
        assert_eq!(seen(&on(0.1), &looks, 16.0 / 9.0, 3), Some(2));
        assert_eq!(seen(&on(0.1), &looks, 16.0 / 9.0, 0), Some(0));
        let mut other = Pixmap::new(1280, 800).unwrap();
        other.fill(Color::from_rgba8(30, 90, 160, 255));
        assert_eq!(seen(&other, &looks, 16.0 / 9.0, 0), None);
    }

    #[test]
    fn reads_notes() {
        let frame = |more: &str, text: &str| format!(r#"<draw:frame presentation:class="notes"{more}><draw:text-box>{text}</draw:text-box></draw:frame>"#);
        let page = |f: String| format!("<draw:page draw:name=\"p\"><text:p>On the slide</text:p><presentation:notes><draw:page-thumbnail/>{f}</presentation:notes></draw:page>");
        let xml = format!(
            "<presentation:notes>{}</presentation:notes><office:presentation>{}{}{}</office:presentation>",
            frame("", "<text:p>master</text:p>"),
            page(frame("", "<text:p>Smile &amp; <text:span>wave</text:span></text:p><text:p>Go</text:p>")),
            page(r#"<draw:frame svg:x="1" presentation:class="page-number"><text:p>7</text:p></draw:frame><draw:custom-shape><text:p>In a box</text:p></draw:custom-shape>"#.into()),
            page(frame(r#" presentation:placeholder="true""#, "")),
        );
        assert_eq!(notes_of(&xml), ["Smile & wave\nGo", "In a box", ""]);
    }
}
