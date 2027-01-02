//! A transparent, click-through window over the whole screen that shows the presenter's laser
//! pointer and what is drawn on the phone. It runs on its own thread, fed by messages, and
//! appears only while it has something to show.
//!
//! On X11 (and XWayland) the window is override-redirect, so it never takes focus from the
//! presentation, and its input region is empty, so clicks go through. With a compositor it uses
//! a 32-bit visual and real transparency; without one it shapes the window to the drawn pixels.
//! On Windows it is a layered window (klink-win).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tiny_skia::{
    FillRule, FilterQuality, Paint, PathBuilder, Pattern, Pixmap, PixmapPaint, SpreadMode, Stroke, StrokeDash,
    Transform,
};

use crate::board::{self, Brush, Drawing, Info, Item, Page, Picture, Pt, Rect, Shape, Shift};
pub use crate::board::{Background, Paper};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Rubber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAction {
    New,
    Next,
    Previous,
    Delete,
    /// The page with this number, from 1.
    To(usize),
}

/// What happens to what is picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    All,
    None,
    Copy,
    Delete,
    /// The one on top: what was just put there.
    Top,
}

/// How the pointer shows where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// The laser dot.
    Dot,
    /// Everything around it goes dark.
    Spot,
    /// What is under it, so many times larger.
    Lens(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// The presenter's pointer at a fraction of the screen (0..1 each way).
    Pointer {
        x: f32,
        y: f32,
        mark: Mark,
    },
    PointerHide,
    /// A drawing session on a pad of `width` x `height` units.
    InkBegin {
        width: f32,
        height: f32,
    },
    /// A pen report in pad units. `touching` draws (or erases); otherwise the tool hovers.
    Ink {
        x: f32,
        y: f32,
        pressure: f32,
        tool: Tool,
        touching: bool,
        active: bool,
    },
    InkClear,
    InkEnd,
    /// How the pen and the eraser work from now on.
    Style(Brush),
    Undo,
    Redo,
    /// What is under the ink, and the lines on a white or black board.
    Background(Background, Paper),
    /// Where a white or black board is moved to, in pad units.
    Camera {
        s: f32,
        x: f32,
        y: f32,
    },
    Select(Select),
    /// The phone shows the page too, and wants pictures of it.
    Watch(bool),
    /// An empty drawing; the one that was open is kept.
    New,
    Open(String),
    /// The kept drawings, for the phone.
    List,
    Delete(String),
    Rename(String, String),
    Page(PageAction),
    /// A PNG (text written on the phone, a picture, a document's page) at pad units, `w` wide.
    Image {
        x: f32,
        y: f32,
        w: f32,
        png: Vec<u8>,
        locked: bool,
    },
    /// Saves the board as a picture in ~/Pictures/Knit.
    Save,
    /// Takes the colour under pad point (x, y) on the screen.
    Pick {
        x: f32,
        y: f32,
    },
    /// Sends a screenshot to the phone (the screen shown under its pad).
    Capture,
}

/// What the board tells the phone.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The page shown, of how many, and what is under its ink.
    Page {
        page: usize,
        pages: usize,
        background: Background,
        paper: Paper,
        camera: Shift,
        /// Where the pad is on the screen.
        pad: Shift,
        name: String,
    },
    /// The page as it is now, for the phone: how often the pen had gone up, and where a white or
    /// black board was moved to then.
    View {
        path: std::path::PathBuf,
        strokes: u32,
        camera: Shift,
    },
    /// So many things are picked.
    Selected(usize),
    Drawings(Vec<Info>),
    Picked([u8; 3]),
    Saved(String),
    Screen(std::path::PathBuf),
    Failed(String),
}

type ReplyFn = Box<dyn Fn(Reply) + Send>;
static REPLY: Mutex<Option<ReplyFn>> = Mutex::new(None);

/// Where the board's replies go (the digitizer plugin, which sends them to the phone).
pub fn on_reply(f: impl Fn(Reply) + Send + 'static) {
    if let Ok(mut r) = REPLY.lock() {
        *r = Some(Box::new(f));
    }
}

fn reply(r: Reply) {
    if let Ok(f) = REPLY.lock()
        && let Some(f) = f.as_ref()
    {
        f(r);
    }
}

struct Shared {
    tx: Sender<Msg>,
    size: (u32, u32),
    backend: &'static str,
}

static OVERLAY: OnceLock<Option<Shared>> = OnceLock::new();
static SNAPSHOT: Mutex<Option<Pixmap>> = Mutex::new(None);

/// The overlay, started on first use. `None` when no display can show it.
fn get() -> Option<&'static Shared> {
    OVERLAY
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            let (ready_tx, ready_rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("overlay".into())
                .spawn(move || match native::Screen::open() {
                    Ok(screen) => {
                        let _ = ready_tx.send(Ok((screen.size(), screen.backend())));
                        run(screen, rx);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                })
                .ok()?;
            match ready_rx.recv() {
                Ok(Ok((size, backend))) => Some(Shared { tx, size, backend }),
                Ok(Err(e)) => {
                    eprintln!("overlay unavailable: {e}");
                    None
                }
                Err(_) => None,
            }
        })
        .as_ref()
}

pub fn send(msg: Msg) -> bool {
    get().is_some_and(|o| o.tx.send(msg).is_ok())
}

/// The screen's size in pixels, if the overlay can show.
pub fn screen_size() -> Option<(u32, u32)> {
    get().map(|o| o.size)
}

pub fn backend() -> &'static str {
    get().map_or("none", |o| o.backend)
}

/// A copy of what the overlay shows now (for tests and `overlay-save`).
pub fn snapshot() -> Option<Pixmap> {
    SNAPSHOT.lock().ok()?.clone()
}

/// Something that can show a frame: the X11 or Windows window.
trait Surface {
    fn size(&self) -> (u32, u32);
    fn show(&mut self, frame: &Pixmap, dirty: Rect) -> Result<(), String>;
    fn hide(&mut self) -> Result<(), String>;
    /// Handles pending window-system events; true when everything must be drawn again.
    fn poll(&mut self) -> bool;
}

/// What the pen is doing now, until it goes up.
#[derive(Debug, Clone, PartialEq)]
enum Doing {
    Nothing,
    /// Ink, a shape, or what the whole-stroke eraser and a move have done so far.
    Item(Item),
    /// Going around things to pick them.
    Lasso(Vec<Pt>),
}

/// What the overlay shows, drawn in pixels.
struct Scene {
    w: u32,
    h: u32,
    /// Ink that stays: the strokes.
    ink: Pixmap,
    /// The page's background, drawn; none when the screen shows through.
    base: Option<Pixmap>,
    /// Whether the ink, and the background, must be drawn again before they show.
    stale: (bool, bool),
    /// The frame sent to the window: background, ink, then pointer and hover marks.
    frame: Pixmap,
    pointer: Option<(Pt, Mark)>,
    /// The screen as it was when the magnifier came up.
    lens: Option<Pixmap>,
    hover: Option<(f32, f32, Tool)>,
    /// Pad units to screen pixels, and the pad's size.
    map: Option<(Shift, f32, f32)>,
    ink_shown: bool,
    pages: Vec<Page>,
    page: usize,
    brush: Brush,
    doing: Doing,
    /// Where a move or a resize of what is picked started.
    grip: Option<(Pt, bool)>,
    /// What is picked, by its place on the page.
    picked: Vec<usize>,
    /// The drawing's file, once there is something to keep.
    id: Option<String>,
    name: String,
    /// Since when something is not kept yet.
    unsaved: Option<Instant>,
    /// The phone shows the page too: pictures of it go there when it changed.
    watched: bool,
    changed: bool,
    /// Whether the pen is down, and how often it has gone up; the phone then drops its own copy of
    /// those strokes.
    down: bool,
    strokes: u32,
}

const POINTER_RADIUS: f32 = 0.012;
const SPOT_RADIUS: f32 = 0.18;
const LENS_RADIUS: f32 = 0.26;
/// How dark it is outside the spotlight, of 255.
const DIM: f32 = 190.0;
const PICKED: [u8; 3] = [10, 132, 255];

impl Scene {
    fn new(w: u32, h: u32) -> Scene {
        let p = || Pixmap::new(w.max(1), h.max(1)).unwrap_or_else(|| unreachable!("non-zero size"));
        Scene {
            w,
            h,
            ink: p(),
            base: None,
            stale: (false, false),
            frame: p(),
            pointer: None,
            lens: None,
            hover: None,
            map: None,
            ink_shown: false,
            pages: vec![Page::default()],
            page: 0,
            brush: Brush::default(),
            doing: Doing::Nothing,
            grip: None,
            picked: Vec::new(),
            id: None,
            name: String::new(),
            unsaved: None,
            watched: false,
            changed: false,
            down: false,
            strokes: 0,
        }
    }

    fn all(&self) -> Rect {
        Rect { x0: 0, y0: 0, x1: self.w as i32, y1: self.h as i32 }
    }

    fn pointer_radius(&self) -> f32 {
        (self.w.min(self.h) as f32 * POINTER_RADIUS).max(6.0)
    }

    /// Around the pointer, everything its mark draws (but for the dark around a spotlight).
    fn mark_radius(&self, mark: Mark) -> f32 {
        let side = self.w.min(self.h) as f32;
        match mark {
            Mark::Dot => self.pointer_radius() * 2.2,
            Mark::Spot => side * SPOT_RADIUS + 2.0,
            Mark::Lens(_) => side * LENS_RADIUS + 4.0,
        }
    }

    fn spot(&self) -> bool {
        matches!(self.pointer, Some((_, Mark::Spot)))
    }

    /// The dark around the spotlight, inside [r] only: a move draws two circles, not the screen.
    fn dim(&mut self, r: Rect, at: Pt) {
        let radius = self.w.min(self.h) as f32 * SPOT_RADIUS;
        let stride = self.w as usize;
        let frame = self.frame.data_mut();
        for y in r.y0..r.y1 {
            let dy = y as f32 + 0.5 - at.1;
            for x in r.x0..r.x1 {
                let far = (x as f32 + 0.5 - at.0).hypot(dy);
                let dark = (DIM * ((far - radius) / 2.0 + 0.5).clamp(0.0, 1.0)) as u16;
                if dark == 0 {
                    continue;
                }
                let i = (y as usize * stride + x as usize) * 4;
                for (c, px) in frame[i..i + 4].iter_mut().enumerate() {
                    let add = if c == 3 { dark } else { 0 };
                    *px = (u16::from(*px) * (255 - dark) / 255 + add).min(255) as u8;
                }
            }
        }
    }

    fn magnify(&mut self, at: Pt, zoom: f32) {
        let (radius, w) = (self.w.min(self.h) as f32 * LENS_RADIUS, self.w as f32);
        let (Some(shot), Some(circle)) = (&self.lens, PathBuilder::from_circle(at.0, at.1, radius)) else {
            return;
        };
        // The screenshot can have more pixels than the overlay, on a scaled screen.
        let s = zoom * w / shot.width() as f32;
        let place = Transform::from_row(s, 0.0, 0.0, s, at.0 * (1.0 - zoom), at.1 * (1.0 - zoom));
        let shader = Pattern::new(shot.as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, 1.0, place);
        let glass = Paint { shader, anti_alias: true, ..Paint::default() };
        self.frame.fill_path(&circle, &glass, FillRule::Winding, Transform::identity(), None);
        let mut rim = Paint { anti_alias: true, ..Paint::default() };
        // Dark around white, to show on any slide.
        for (shade, width) in [(40, 7.0), (255, 3.0)] {
            rim.set_color_rgba8(shade, shade, shade, 255);
            let line = Stroke { width, ..Stroke::default() };
            self.frame.stroke_path(&circle, &rim, &line, Transform::identity(), None);
        }
    }

    fn camera(&self) -> Shift {
        self.pages[self.page].camera()
    }

    /// From page to screen.
    fn area(&self, r: Rect) -> Rect {
        let c = self.camera();
        let (a, b) = (c.of((r.x0 as f32, r.y0 as f32)), c.of((r.x1 as f32, r.y1 as f32)));
        Rect::around(a.0, a.1, 2.0).union(Rect::around(b.0, b.1, 2.0))
    }

    fn doing(&self) -> Option<&Item> {
        match &self.doing {
            Doing::Item(i) => Some(i),
            _ => None,
        }
    }

    /// The box around what is picked, on the page.
    fn picked_box(&self) -> Option<Rect> {
        let bounds =
            (!self.picked.is_empty()).then(|| self.pages[self.page].bounds(&self.picked, self.doing()))?;
        bounds.map(|r| r.grown((8.0 / self.camera().s) as i32))
    }

    /// How near the corner of that box resizes, on the screen.
    fn grip_size(&self) -> f32 {
        24.0 * self.scale().max(1.0)
    }

    /// Whether what is being drawn shows on top of the ink, and becomes ink when the pen goes up.
    fn preview(&self) -> Option<&Item> {
        self.doing().filter(|i| i.translucent() || matches!(i, Item::Shape { .. }))
    }

    fn mark_rect(&self) -> Option<Rect> {
        let a = self.pointer.map(|((x, y), mark)| Rect::around(x, y, self.mark_radius(mark)));
        let b = self.hover.map(|(x, y, _)| Rect::around(x, y, self.rubber().max(24.0) + 4.0));
        let c = self.preview().and_then(Item::bounds).map(|r| self.area(r));
        let d = self.picked_box().map(|r| self.area(r).grown(self.grip_size() as i32));
        let e = match &self.doing {
            Doing::Lasso(points) => points
                .iter()
                .map(|p| self.camera().of(*p))
                .map(|p| Rect::around(p.0, p.1, 4.0))
                .reduce(Rect::union),
            _ => None,
        };
        [a, b, c, d, e].into_iter().flatten().reduce(Rect::union)
    }

    fn visible(&self) -> bool {
        self.pointer.is_some() || self.hover.is_some() || self.ink_shown
    }

    fn pad(&self) -> Shift {
        self.map.map_or(Shift::NONE, |m| m.0)
    }

    fn scale(&self) -> f32 {
        self.pad().s.clamp(0.5, 4.0)
    }

    /// Half as wide as what the eraser takes, on the screen.
    fn rubber(&self) -> f32 {
        14.0 * self.scale() * self.brush.size.max(1.0) * if self.brush.whole { 0.6 } else { 1.0 }
    }

    /// The pad point (x, y) in screen pixels, clamped to the screen.
    pub fn screen_point(&self, x: f32, y: f32) -> (u32, u32) {
        let (sx, sy) = self.pad().of((x, y));
        (
            (sx.max(0.0) as u32).min(self.w.saturating_sub(1)),
            (sy.max(0.0) as u32).min(self.h.saturating_sub(1)),
        )
    }

    fn page_reply(&self) {
        let page = &self.pages[self.page];
        reply(Reply::Page {
            page: self.page + 1,
            pages: self.pages.len(),
            background: page.background,
            paper: page.paper,
            // As the phone moves it: in its pad's units.
            camera: page.camera().seen_through(self.pad().inverse()),
            pad: self.pad(),
            name: self.name.clone(),
        });
    }

    fn picked_reply(&self) {
        reply(Reply::Selected(self.picked.len()));
    }

    fn unpick(&mut self) {
        if !self.picked.is_empty() {
            self.picked.clear();
            self.changed = true;
            self.picked_reply();
        }
    }

    /// The page changed: it is drawn again, kept, and shown on the phone.
    fn touched(&mut self, base: bool) -> Option<Rect> {
        self.stale = (true, self.stale.1 || base);
        self.edited();
        Some(self.all())
    }

    fn edited(&mut self) {
        self.changed = true;
        self.unsaved.get_or_insert_with(Instant::now);
    }

    /// Draws what is stale again from the page's items.
    fn fresh(&mut self) {
        let (ink, base) = std::mem::take(&mut self.stale);
        let (page, camera) = (&self.pages[self.page], self.camera());
        if base {
            self.base = page.base(self.w, self.h, camera);
        }
        if ink || base {
            let doing = match &self.doing {
                Doing::Item(i @ (Item::Hide(_) | Item::Move(..))) => Some(i),
                _ => None,
            };
            if let Some(ink) = page.ink(self.w, self.h, camera, doing) {
                self.ink = ink;
            }
            // Ink that is still being drawn.
            if let Some(item @ Item::Stroke { .. }) = self.doing()
                && !item.translucent()
            {
                let item = item.clone();
                item.render(&mut self.ink, camera);
            }
        }
    }

    /// The pen went up: what it did becomes part of the page.
    fn finish(&mut self) -> Option<Rect> {
        self.grip = None;
        match std::mem::replace(&mut self.doing, Doing::Nothing) {
            Doing::Nothing => None,
            Doing::Lasso(line) => {
                let page = &self.pages[self.page];
                let drawn = line.iter().map(|p| Rect::around(p.0, p.1, 0.0)).reduce(Rect::union);
                let size = drawn.map_or(0, |r| (r.x1 - r.x0).max(r.y1 - r.y0)) as f32 * self.camera().s;
                self.picked = if size < 16.0 {
                    // A tap picks the top one there.
                    let hit = page.at(line[0], 12.0 * self.scale() / self.camera().s, None);
                    page.things(None)
                        .iter()
                        .rev()
                        .map(|t| t.0)
                        .find(|i| hit.contains(i))
                        .into_iter()
                        .collect()
                } else {
                    page.within(&line)
                };
                self.changed = true;
                self.picked_reply();
                Some(self.all())
            }
            Doing::Item(Item::Move(_, by)) if by == Shift::NONE => None,
            Doing::Item(Item::Hide(gone)) if gone.is_empty() => None,
            Doing::Item(item) => {
                let camera = self.camera();
                let dirty = match &item {
                    Item::Stroke { color, erase, points, .. } if !item.translucent() => {
                        // The last half of the last piece.
                        let (&last, before) = (points.last()?, points[points.len().saturating_sub(2)]);
                        let r = board::piece(
                            &mut self.ink,
                            *color,
                            *erase,
                            before,
                            last,
                            last,
                            camera.transform(),
                        );
                        Some(self.area(r))
                    }
                    Item::Stroke { .. } | Item::Shape { .. } => {
                        item.render(&mut self.ink, camera);
                        item.bounds().map(|r| self.area(r))
                    }
                    _ => {
                        self.stale.0 = true;
                        Some(self.all())
                    }
                };
                self.pages[self.page].push(item);
                self.edited();
                dirty
            }
        }
    }

    fn show_page(&mut self, page: usize) -> Option<Rect> {
        if page != self.page
            && let Some(left) = self.pages.get(self.page)
        {
            left.forget();
        }
        self.page = page.min(self.pages.len() - 1);
        self.page_reply();
        self.touched(true)
    }

    /// Keeps the drawing in its file, if something changed since.
    fn save(&mut self) -> Result<(), String> {
        let Some(dir) = board::dir() else { return Ok(()) };
        if self.unsaved.take().is_none() || (self.id.is_none() && self.pages.iter().all(Page::is_empty)) {
            return Ok(());
        }
        let id = self.id.get_or_insert_with(|| board::now().to_string()).clone();
        // The pages are lent to it, not copied.
        let mut d = Drawing {
            id,
            name: self.name.clone(),
            w: self.w,
            h: self.h,
            pages: std::mem::take(&mut self.pages),
        };
        let saved = d.save(dir);
        self.pages = d.pages;
        saved
    }

    fn replace(&mut self, pages: Vec<Page>, id: Option<String>, name: String) -> Option<Rect> {
        self.unpick();
        (self.pages, self.page, self.id, self.name) = (pages, 0, id, name);
        self.ink_shown = true;
        self.page_reply();
        let dirty = self.touched(true);
        self.unsaved = None;
        dirty
    }

    /// A picture of the page for the phone: the part its pad covers, as sharp as the pad. And where
    /// it was moved to then.
    fn view(&mut self) -> Option<(Pixmap, Shift)> {
        let (pad, w, h) = self.map?;
        let s = (MAX_VIEW / w.max(h)).min(1.0);
        // From the screen to the picture.
        let m = pad.inverse().then(Shift { s, x: 0.0, y: 0.0 });
        let camera = self.camera();
        let doing = self.doing().filter(|i| matches!(i, Item::Hide(_) | Item::Move(..)));
        let page = &self.pages[self.page];
        let mut p = page.ink((w * s) as u32, (h * s) as u32, camera.then(m), doing)?;
        if page.plain() && page.things(None).iter().any(|t| t.1.locked()) {
            let ink = std::mem::replace(&mut p, Pixmap::new((w * s) as u32, (h * s) as u32)?);
            page.documents(&mut p, camera.then(m));
            p.draw_pixmap(0, 0, ink.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        self.draw_picked(&mut p, camera.then(m), m.s);
        Some((p, camera.seen_through(pad.inverse())))
    }

    /// The box around what is picked, with the corner that resizes it.
    fn draw_picked(&self, p: &mut Pixmap, m: Shift, s: f32) {
        let Some(r) = self.picked_box() else { return };
        let (a, b) = (m.of((r.x0 as f32, r.y0 as f32)), m.of((r.x1 as f32, r.y1 as f32)));
        let mut blue = Paint { anti_alias: true, ..Paint::default() };
        blue.set_color_rgba8(PICKED[0], PICKED[1], PICKED[2], 255);
        let dash = StrokeDash::new(vec![10.0 * s, 7.0 * s], 0.0);
        let line = Stroke { width: 2.0 * s, dash, ..Stroke::default() };
        if let Some(r) = tiny_skia::Rect::from_ltrb(a.0, a.1, b.0.max(a.0 + 1.0), b.1.max(a.1 + 1.0)) {
            p.stroke_path(&PathBuilder::from_rect(r), &blue, &line, Transform::identity(), None);
        }
        if let Some(c) = PathBuilder::from_circle(b.0, b.1, self.grip_size() * 0.4 * s) {
            p.fill_path(&c, &blue, FillRule::Winding, Transform::identity(), None);
        }
    }

    /// Applies a message; returns the screen area that changed.
    fn apply(&mut self, msg: Msg) -> Option<Rect> {
        let before = self.mark_rect();
        let dirty = self.change(msg);
        [before, self.mark_rect(), dirty].into_iter().flatten().reduce(Rect::union)
    }

    fn change(&mut self, msg: Msg) -> Option<Rect> {
        // Anything but the pen itself ends what the pen was doing.
        let ended = match msg {
            Msg::Pointer { .. } | Msg::PointerHide | Msg::Ink { .. } | Msg::Watch(_) | Msg::Capture => None,
            _ => self.finish(),
        };
        let dirty = match msg {
            Msg::Pointer { x, y, mark } => {
                let was = self.spot();
                let at = (x.clamp(0.0, 1.0) * self.w as f32, y.clamp(0.0, 1.0) * self.h as f32);
                self.pointer = Some((at, mark));
                (was != self.spot()).then(|| self.all())
            }
            Msg::PointerHide => {
                let was = self.spot();
                (self.pointer, self.lens) = (None, None);
                was.then(|| self.all())
            }
            Msg::InkBegin { width, height } => {
                let (w, h) = (width.max(1.0), height.max(1.0));
                let s = (self.w as f32 / w).min(self.h as f32 / h);
                let pad = Shift { s, x: (self.w as f32 - w * s) / 2.0, y: (self.h as f32 - h * s) / 2.0 };
                self.map = Some((pad, w, h));
                // A new pad size (the phone turned, or went full screen) keeps the board.
                self.ink_shown = true;
                (self.strokes, self.down, self.changed) = (0, false, true);
                self.page_reply();
                self.picked_reply();
                Some(self.all())
            }
            Msg::Ink { x, y, pressure, tool, touching, active } => {
                let (sx, sy) = self.pad().of((x, y));
                self.ink_shown = true;
                self.hover = active.then_some((sx, sy, tool));
                let down = touching && active;
                if self.down && !down {
                    self.strokes += 1;
                    self.changed = true;
                }
                self.down = down;
                if down { self.stroke(sx, sy, pressure, tool) } else { self.finish() }
            }
            Msg::InkClear => {
                self.unpick();
                let page = &mut self.pages[self.page];
                if !page.is_empty() {
                    page.push(Item::Clear);
                }
                self.touched(false)
            }
            Msg::InkEnd => {
                if let Err(e) = self.save() {
                    eprintln!("board: {e}");
                }
                *self = Scene { pointer: self.pointer, ..Scene::new(self.w, self.h) };
                Some(self.all())
            }
            Msg::Style(brush) => {
                if !brush.select {
                    self.unpick();
                }
                self.brush = Brush {
                    size: brush.size.clamp(0.1, 8.0),
                    opacity: brush.opacity.clamp(0.05, 1.0),
                    ..brush
                };
                Some(self.all())
            }
            Msg::Undo | Msg::Redo => {
                self.unpick();
                let page = &mut self.pages[self.page];
                let (from, to) = match msg {
                    Msg::Undo => (&mut page.items, &mut page.undone),
                    _ => (&mut page.undone, &mut page.items),
                };
                let item = from.pop();
                let base = item.as_ref().is_some_and(Item::locked);
                to.extend(item);
                self.touched(base)
            }
            Msg::Background(b, paper) => {
                let page = &mut self.pages[self.page];
                (page.background, page.paper) = (b, paper);
                self.ink_shown = true;
                self.page_reply();
                self.touched(true)
            }
            Msg::Camera { s, x, y } => {
                let camera = Shift { s: s.clamp(0.05, 20.0), x, y }.seen_through(self.pad());
                let page = &mut self.pages[self.page];
                if !page.plain() || page.camera == camera || ![s, x, y].iter().all(|v| v.is_finite()) {
                    return ended;
                }
                page.camera = camera;
                self.touched(true)
            }
            Msg::Page(action) => {
                self.unpick();
                match action {
                    PageAction::New => {
                        let Page { background, paper, .. } = self.pages[self.page];
                        let background =
                            if background == Background::Screen { Background::None } else { background };
                        self.pages.insert(self.page + 1, Page { background, paper, ..Page::default() });
                        self.show_page(self.page + 1)
                    }
                    PageAction::Next => self.show_page((self.page + 1).min(self.pages.len() - 1)),
                    PageAction::To(n) => self.show_page(n.saturating_sub(1)),
                    PageAction::Previous => self.show_page(self.page.saturating_sub(1)),
                    PageAction::Delete => {
                        self.pages.remove(self.page);
                        if self.pages.is_empty() {
                            self.pages.push(Page::default());
                        }
                        self.page = self.page.min(self.pages.len() - 1);
                        self.show_page(self.page)
                    }
                }
            }
            Msg::Image { x, y, w, png, locked } => {
                let pix = Picture::new(png)?;
                let at = self.camera().inverse();
                let (px, py) = at.of(self.pad().of((x, y)));
                let w = (w * self.pad().s * at.s).max(1.0);
                let page = &mut self.pages[self.page];
                page.push(Item::Image { x: px, y: py, w, pix, locked });
                self.ink_shown = true;
                self.touched(locked)
            }
            Msg::Select(what) => {
                let page = &mut self.pages[self.page];
                match what {
                    Select::None => self.unpick(),
                    Select::All => {
                        self.picked =
                            page.things(None).iter().filter(|t| !t.1.locked()).map(|t| t.0).collect();
                        self.picked_reply();
                    }
                    Select::Top => {
                        self.picked = page
                            .things(None)
                            .last()
                            .filter(|t| !t.1.locked())
                            .map(|t| t.0)
                            .into_iter()
                            .collect();
                        self.picked_reply();
                    }
                    Select::Copy if !self.picked.is_empty() => {
                        let by = 30.0 / page.camera().s;
                        self.picked = page.duplicate(&self.picked, Shift { s: 1.0, x: by, y: by });
                    }
                    Select::Delete if !self.picked.is_empty() => {
                        page.push(Item::Hide(std::mem::take(&mut self.picked)));
                        self.picked_reply();
                    }
                    _ => return ended,
                }
                self.touched(false)
            }
            Msg::Watch(on) => {
                (self.watched, self.changed) = (on, on);
                None
            }
            Msg::New => {
                self.kept();
                let Page { background, paper, .. } = self.pages[self.page];
                let background = if background == Background::Screen { Background::None } else { background };
                self.replace(vec![Page { background, paper, ..Page::default() }], None, String::new())
            }
            Msg::Open(mut id) => {
                self.kept();
                if id == "last" {
                    let all = board::dir().map(board::list).unwrap_or_default();
                    id = all.into_iter().next()?.id;
                }
                let open = board::dir().ok_or("drawings are not kept here".into());
                match open.and_then(|dir| Drawing::open(dir, &id, self.w, self.h)) {
                    Ok(d) => self.replace(d.pages, Some(d.id), d.name),
                    Err(e) => {
                        reply(Reply::Failed(e));
                        None
                    }
                }
            }
            Msg::List => {
                self.kept();
                reply(Reply::Drawings(board::dir().map(board::list).unwrap_or_default()));
                None
            }
            Msg::Delete(id) => {
                let done = board::dir().map_or(Ok(()), |dir| board::delete(dir, &id));
                let open = self.id.as_deref() == Some(&id);
                if let Err(e) = done {
                    reply(Reply::Failed(e));
                } else if open {
                    self.replace(vec![Page::default()], None, String::new());
                }
                reply(Reply::Drawings(board::dir().map(board::list).unwrap_or_default()));
                open.then(|| self.all())
            }
            // The open one is kept with its new name, in time.
            Msg::Rename(id, name) => {
                if id == "current" || self.id.as_deref() == Some(&id) {
                    self.name = name;
                    self.unsaved.get_or_insert_with(Instant::now);
                    self.page_reply();
                    return ended;
                }
                if let Some(Err(e)) = board::dir().map(|dir| board::rename(dir, &id, &name)) {
                    reply(Reply::Failed(e));
                }
                reply(Reply::Drawings(board::dir().map(board::list).unwrap_or_default()));
                None
            }
            // Handled by `run`, which can hide the window and take screenshots.
            Msg::Save | Msg::Pick { .. } | Msg::Capture => None,
        };
        [ended, dirty].into_iter().flatten().reduce(Rect::union)
    }

    /// Saves, and tells the phone when that failed.
    fn kept(&mut self) {
        if let Err(e) = self.save() {
            reply(Reply::Failed(e));
        }
    }

    /// The pen at screen point (x, y), down.
    fn stroke(&mut self, x: f32, y: f32, pressure: f32, tool: Tool) -> Option<Rect> {
        let camera = self.camera();
        let p = camera.inverse().of((x, y));
        let erase = tool == Tool::Rubber;
        if erase && self.brush.whole {
            self.unpick();
            let mut gone = match std::mem::replace(&mut self.doing, Doing::Nothing) {
                Doing::Item(Item::Hide(gone)) => gone,
                _ => Vec::new(),
            };
            let so_far = Item::Hide(std::mem::take(&mut gone));
            let hit = self.pages[self.page].at(p, self.rubber() / camera.s, Some(&so_far));
            let Item::Hide(mut gone) = so_far else { return None };
            let new = !hit.is_empty();
            gone.extend(hit);
            self.doing = Doing::Item(Item::Hide(gone));
            return new.then(|| {
                (self.stale.0, self.changed) = (true, true);
                self.all()
            });
        }
        if self.brush.select && !erase {
            return self.pick(p, (x, y));
        }
        let width = match () {
            () if erase => self.rubber() * 2.0,
            () if self.brush.marker => 22.0 * self.scale() * self.brush.size,
            () if self.brush.shape != Shape::Free => 5.0 * self.scale() * self.brush.size,
            () => (1.5 + 5.0 * pressure.clamp(0.0, 1.0)) * self.scale() * self.brush.size,
        } / camera.s;
        let Brush { color, opacity, shape, fill, marker, .. } = self.brush;
        if !erase && shape != Shape::Free && !marker {
            match &mut self.doing {
                Doing::Item(Item::Shape { to, .. }) => *to = p,
                _ => {
                    self.doing =
                        Doing::Item(Item::Shape { shape, color, opacity, fill, width, from: p, to: p })
                }
            }
            return None; // mark_rect covers the preview
        }
        let pt = (p.0, p.1, width);
        let ended = match &mut self.doing {
            Doing::Item(Item::Stroke { points, erase: e, .. }) if *e == erase => {
                if points.last() == Some(&pt) {
                    return None;
                }
                points.push(pt);
                None
            }
            _ => {
                let ended = self.finish();
                let opacity = if erase { 1.0 } else { opacity };
                self.doing = Doing::Item(Item::Stroke { color, opacity, erase, points: vec![pt] });
                ended
            }
        };
        let Doing::Item(item @ Item::Stroke { points, .. }) = &self.doing else { return ended };
        if item.translucent() {
            return ended; // mark_rect covers the preview
        }
        // A point's curve is known once the next one is here.
        let n = points.len();
        let (a, b, c) = (points[n.saturating_sub(3)], points[n.saturating_sub(2)], points[n - 1]);
        let a = if n == 2 { b } else { a };
        let r = board::piece(&mut self.ink, color, erase, a, b, c, camera.transform());
        let r = Some(self.area(r));
        [ended, r].into_iter().flatten().reduce(Rect::union)
    }

    /// The pen with the picking tool: around things, or on what is picked to move or resize it.
    fn pick(&mut self, p: Pt, screen: Pt) -> Option<Rect> {
        match &mut self.doing {
            Doing::Lasso(line) => {
                line.push(p);
                return None;
            }
            Doing::Item(Item::Move(which, by)) => {
                let (start, resize) = self.grip?;
                let (which, old) = (which.clone(), *by);
                let new = if resize {
                    // From the corner across, which stays where it is.
                    let r = self.pages[self.page].bounds(&which, None)?;
                    let (x, y) = (r.x0 as f32, r.y0 as f32);
                    let s = ((p.0 - x).hypot(p.1 - y) / (start.0 - x).hypot(start.1 - y).max(1.0))
                        .clamp(0.05, 20.0);
                    Shift { s, x: x - x * s, y: y - y * s }
                } else {
                    Shift { s: 1.0, x: p.0 - start.0, y: p.1 - start.1 }
                };
                if new == old {
                    return None;
                }
                self.doing = Doing::Item(Item::Move(which, new));
                (self.stale.0, self.changed) = (true, true);
                return Some(self.all());
            }
            _ => {}
        }
        if let Some(r) = self.picked_box() {
            let on = self.area(r);
            let resize = (screen.0 - on.x1 as f32).hypot(screen.1 - on.y1 as f32) < self.grip_size() * 1.5;
            if resize || on.has(screen) {
                self.grip = Some((p, resize));
                self.doing = Doing::Item(Item::Move(self.picked.clone(), Shift::NONE));
                return None;
            }
        }
        self.unpick();
        self.doing = Doing::Lasso(vec![p]);
        Some(self.all())
    }

    /// The frozen screen for a Screen background, taken by `run`.
    fn set_shot(&mut self, png: Vec<u8>) {
        self.pages[self.page].shot = Picture::new(png);
    }

    /// Rebuilds the frame inside [r]: the background, the ink, then the marks.
    fn compose(&mut self, r: Rect) {
        self.fresh();
        let stride = self.w as usize * 4;
        let (x0, x1) = (r.x0 as usize * 4, r.x1 as usize * 4);
        {
            let ink = self.ink.data();
            let frame = self.frame.data_mut();
            match &self.base {
                None => {
                    for y in r.y0 as usize..r.y1 as usize {
                        frame[y * stride + x0..y * stride + x1]
                            .copy_from_slice(&ink[y * stride + x0..y * stride + x1]);
                    }
                }
                // Premultiplied ink over the background.
                Some(base) => {
                    let base = base.data();
                    for y in r.y0 as usize..r.y1 as usize {
                        for i in (y * stride + x0..y * stride + x1).step_by(4) {
                            let a = u16::from(ink[i + 3]);
                            for c in 0..4 {
                                frame[i + c] = (u16::from(ink[i + c])
                                    + u16::from(base[i + c]) * (255 - a) / 255)
                                    .min(255) as u8;
                            }
                        }
                    }
                }
            }
        }
        if let Some(item) = self.preview() {
            let (item, camera) = (item.clone(), self.camera());
            item.render(&mut self.frame, camera);
        }
        if !self.picked.is_empty() {
            let mut frame =
                std::mem::replace(&mut self.frame, Pixmap::new(1, 1).unwrap_or_else(|| unreachable!()));
            self.draw_picked(&mut frame, self.camera(), 1.0);
            self.frame = frame;
        }
        if let Doing::Lasso(line) = &self.doing {
            let mut pb = PathBuilder::new();
            for (i, p) in line.iter().map(|p| self.pages[self.page].camera().of(*p)).enumerate() {
                if i == 0 { pb.move_to(p.0, p.1) } else { pb.line_to(p.0, p.1) }
            }
            if let Some(path) = pb.finish() {
                let mut blue = Paint { anti_alias: true, ..Paint::default() };
                blue.set_color_rgba8(PICKED[0], PICKED[1], PICKED[2], 255);
                let line =
                    Stroke { width: 2.0, dash: StrokeDash::new(vec![10.0, 7.0], 0.0), ..Stroke::default() };
                self.frame.stroke_path(&path, &blue, &line, Transform::identity(), None);
            }
        }
        if let Some((x, y, tool)) = self.hover {
            let mut paint = Paint { anti_alias: true, ..Paint::default() };
            let (c, rad) = match tool {
                Tool::Pen => ([self.brush.color[0], self.brush.color[1], self.brush.color[2], 200], 4.0),
                Tool::Rubber => ([150, 150, 150, 200], self.rubber()),
            };
            paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
            if let Some(circle) = PathBuilder::from_circle(x, y, rad) {
                let ring = Stroke { width: 2.0, ..Stroke::default() };
                self.frame.stroke_path(&circle, &paint, &ring, Transform::identity(), None);
            }
        }
        match self.pointer {
            Some((at, Mark::Spot)) => self.dim(r, at),
            Some((at, Mark::Lens(zoom))) => self.magnify(at, zoom),
            _ => {}
        }
        if let Some(((x, y), Mark::Dot)) = self.pointer {
            let rad = self.pointer_radius();
            let mut paint = Paint { anti_alias: true, ..Paint::default() };
            for (k, alpha) in [(2.0, 40u8), (1.5, 70), (1.0, 255)] {
                paint.set_color_rgba8(255, 30, 30, alpha);
                if let Some(circle) = PathBuilder::from_circle(x, y, rad * k) {
                    self.frame.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            paint.set_color_rgba8(255, 220, 220, 255);
            if let Some(core) = PathBuilder::from_circle(x, y, rad * 0.35) {
                self.frame.fill_path(&core, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}

/// How long the pointer stays without news, as the desktop's 500 ms timer.
const POINTER_TIMEOUT: Duration = Duration::from_millis(500);

/// A drawing is kept this long after something changed on it.
const SAVE_AFTER: Duration = Duration::from_secs(2);

/// The longest side of the phone's picture of the page, and of a saved one.
const MAX_VIEW: f32 = 1600.0;
const MAX_SAVED: u32 = 8192;

/// A screenshot of the primary monitor (what the overlay covers), as PNG whatever the file's name.
#[cfg(windows)]
fn screenshot(path: &std::path::Path) -> Result<(), String> {
    let (w, h, rgba) = klink_win::screen::capture()?;
    let size = tiny_skia::IntSize::from_wh(w, h).ok_or("no screen")?;
    let shot = Pixmap::from_vec(rgba, size).ok_or("the screenshot failed")?;
    shot.save_png(path).map_err(|e| e.to_string())
}

/// A screenshot of the whole desktop (what the overlay covers), with KDE's Spectacle, else grim.
#[cfg(not(windows))]
fn screenshot(path: &std::path::Path) -> Result<(), String> {
    let _ = std::fs::remove_file(path);
    let spectacle = std::process::Command::new("spectacle").args(["-b", "-n", "-f", "-o"]).arg(path).output();
    if !path.exists() {
        let grim = std::process::Command::new("grim").arg(path).output();
        if !path.exists() {
            return Err(match (spectacle, grim) {
                (Err(_), Err(_)) => "no screenshot tool: install Spectacle (KDE) or grim".into(),
                _ => "the screenshot failed".into(),
            });
        }
    }
    Ok(())
}

fn temp(name: &str) -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into).join(name)
}

/// Knit\Board <local time>.png in the user's Pictures folder.
#[cfg(windows)]
fn save_path() -> std::path::PathBuf {
    klink_win::pictures()
        .unwrap_or_else(std::env::temp_dir)
        .join("Knit")
        .join(format!("Board {}.png", klink_win::local_stamp()))
}

/// ~/Pictures/Knit/Board <local time>.png
#[cfg(not(windows))]
fn save_path() -> std::path::PathBuf {
    let stamp = std::process::Command::new("date")
        .arg("+%Y-%m-%d %H.%M.%S")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}",
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
            )
        });
    let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, Into::into);
    home.join("Pictures/Knit").join(format!("Board {stamp}.png"))
}

fn run(mut screen: native::Screen, rx: Receiver<Msg>) {
    let (w, h) = screen.size();
    let mut scene = Scene::new(w, h);
    let mut last_pointer = Instant::now();
    let mut shown = false;
    let (encoding, mut views) = (Arc::new(AtomicBool::new(false)), 0);
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut dirty = None;
        // Take every waiting message before drawing, so a burst becomes one frame.
        let mut msgs: Vec<Msg> = msg.into_iter().collect();
        msgs.extend(rx.try_iter());
        for m in msgs {
            match &m {
                Msg::Pointer { mark, .. } => {
                    // shortcut: the slide as it was when the magnifier came up; take it again on
                    // the way if people change slides or play a video under it.
                    if matches!(mark, Mark::Lens(_)) && scene.lens.is_none() {
                        let path = temp("knit-lens.png");
                        match screenshot(&path)
                            .and_then(|()| Pixmap::load_png(&path).map_err(|e| e.to_string()))
                        {
                            Ok(shot) => scene.lens = Some(shot),
                            Err(e) => eprintln!("overlay: {e}"),
                        }
                        let _ = std::fs::remove_file(&path);
                    }
                    last_pointer = Instant::now();
                }
                Msg::Background(Background::Screen, _) => {
                    // The screen without the overlay on it.
                    if shown {
                        let _ = screen.hide();
                        shown = false;
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    let path = temp("knit-board-shot.png");
                    match screenshot(&path).and_then(|()| std::fs::read(&path).map_err(|e| e.to_string())) {
                        Ok(shot) => scene.set_shot(shot),
                        Err(e) => {
                            reply(Reply::Failed(e));
                            continue;
                        }
                    }
                }
                Msg::Pick { x, y } => {
                    let path = temp("knit-board-pick.png");
                    match screenshot(&path).and_then(|()| Pixmap::load_png(&path).map_err(|e| e.to_string()))
                    {
                        Ok(shot) => {
                            let (sx, sy) = scene.screen_point(*x, *y);
                            let (px, py) = (sx * shot.width() / w.max(1), sy * shot.height() / h.max(1));
                            if let Some(c) = shot.pixel(px, py) {
                                let c = c.demultiply();
                                let color = [c.red(), c.green(), c.blue()];
                                scene.brush.color = color;
                                reply(Reply::Picked(color));
                            }
                        }
                        Err(e) => reply(Reply::Failed(e)),
                    }
                }
                Msg::Capture => {
                    // Small and quick: a JPEG of what the screen shows now, ink included.
                    let path = temp("knit-board-screen.jpg");
                    match screenshot(&path) {
                        Ok(()) => reply(Reply::Screen(path)),
                        Err(e) => reply(Reply::Failed(e)),
                    }
                }
                Msg::Save => {
                    let path = save_path();
                    let _ = path.parent().map(std::fs::create_dir_all);
                    // On the bare screen the ink is saved with what it was drawn over.
                    let page = &scene.pages[scene.page];
                    let r = if page.background == Background::None {
                        screenshot(&path)
                    } else {
                        let picture =
                            page.picture(w, h, MAX_SAVED).ok_or("no memory for the picture".to_string());
                        picture.and_then(|p| p.save_png(&path).map_err(|e| e.to_string()))
                    };
                    match r {
                        Ok(()) => reply(Reply::Saved(path.display().to_string())),
                        Err(e) => reply(Reply::Failed(e)),
                    }
                }
                _ => {}
            }
            dirty = [dirty, scene.apply(m)].into_iter().flatten().reduce(Rect::union);
        }
        if scene.pointer.is_some() && last_pointer.elapsed() > POINTER_TIMEOUT {
            dirty = [dirty, scene.apply(Msg::PointerHide)].into_iter().flatten().reduce(Rect::union);
        }
        if !scene.down && scene.unsaved.is_some_and(|t| t.elapsed() > SAVE_AFTER) {
            scene.kept();
        }
        // While the pen draws the phone shows its own ink.
        let busy = scene.down && !matches!(scene.doing, Doing::Item(Item::Hide(_) | Item::Move(..)));
        if scene.watched && scene.changed && !busy && !encoding.load(Ordering::Acquire) {
            scene.changed = false;
            let strokes = scene.strokes;
            if let Some((view, camera)) = scene.view() {
                // One of a few names, as the last one may still be on its way.
                views = (views + 1) % 8;
                let path = temp(&format!("knit-board-view-{views}.png"));
                encoding.store(true, Ordering::Release);
                let encoding = encoding.clone();
                std::thread::spawn(move || {
                    if view.save_png(&path).is_ok() {
                        reply(Reply::View { path, strokes, camera });
                    }
                    encoding.store(false, Ordering::Release);
                });
            }
        }
        if screen.poll() && shown {
            dirty = Some(Rect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 });
        }
        if !scene.visible() {
            if shown {
                let _ = screen.hide();
                shown = false;
            }
            if dirty.is_some() {
                scene.compose(Rect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 });
                publish(&scene.frame);
            }
            continue;
        }
        if !shown {
            dirty = Some(Rect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 });
        }
        if let Some(r) = dirty.and_then(|r| r.clamp(w, h)) {
            scene.compose(r);
            if let Err(e) = screen.show(&scene.frame, r) {
                eprintln!("overlay: {e}");
            }
            shown = true;
            publish(&scene.frame);
        }
    }
}

fn publish(frame: &Pixmap) {
    if let Ok(mut s) = SNAPSHOT.lock() {
        *s = Some(frame.clone());
    }
}

#[cfg(windows)]
mod native {
    use super::*;

    pub struct Screen(klink_win::screen::Window);

    impl Screen {
        pub fn open() -> Result<Screen, String> {
            klink_win::screen::Window::open().map(Screen)
        }
        pub fn backend(&self) -> &'static str {
            "windows"
        }
    }

    impl Surface for Screen {
        fn size(&self) -> (u32, u32) {
            self.0.size()
        }
        fn show(&mut self, frame: &Pixmap, dirty: Rect) -> Result<(), String> {
            let (w, h) = self.0.size();
            let Some(r) = dirty.clamp(w, h) else { return Ok(()) };
            self.0.show(frame.data(), (r.x0 as u32, r.y0 as u32, r.x1 as u32, r.y1 as u32))
        }
        fn hide(&mut self) -> Result<(), String> {
            self.0.hide();
            Ok(())
        }
        fn poll(&mut self) -> bool {
            self.0.poll();
            false
        }
    }
}

#[cfg(not(windows))]
use x11 as native;

#[cfg(not(windows))]
mod x11 {
    use super::*;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::shape::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{self, ConnectionExt as _, ImageFormat, ImageOrder};
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    pub struct Screen {
        conn: RustConnection,
        window: u32,
        gc: u32,
        depth: u8,
        x: i16,
        y: i16,
        w: u16,
        h: u16,
        /// With no compositor: a 1-bit mask of the drawn pixels, the window's shape.
        mask: Option<(u32, u32, Vec<u8>)>,
        mapped: bool,
        last_raise: Instant,
        lsb_first: bool,
    }

    impl Screen {
        pub fn open() -> Result<Screen, String> {
            if std::env::var_os("DISPLAY").is_none() {
                return Err("no DISPLAY (the overlay needs X11 or XWayland)".into());
            }
            let (conn, n) = x11rb::connect(None).map_err(|e| format!("X11: {e}"))?;
            let screen = conn.setup().roots[n].clone();
            let root = screen.root;
            // The primary monitor, else the whole root window.
            let (mut x, mut y, mut w, mut h) = (0i16, 0i16, screen.width_in_pixels, screen.height_in_pixels);
            if let Ok(Ok(primary)) = conn.randr_get_output_primary(root).map(|c| c.reply())
                && primary.output != 0
                && let Ok(Ok(res)) = conn.randr_get_screen_resources_current(root).map(|c| c.reply())
                && let Ok(Ok(out)) =
                    conn.randr_get_output_info(primary.output, res.config_timestamp).map(|c| c.reply())
                && out.crtc != 0
                && let Ok(Ok(crtc)) =
                    conn.randr_get_crtc_info(out.crtc, res.config_timestamp).map(|c| c.reply())
                && crtc.width > 0
            {
                (x, y, w, h) = (crtc.x, crtc.y, crtc.width, crtc.height);
            }
            let cm = conn
                .intern_atom(false, format!("_NET_WM_CM_S{n}").as_bytes())
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?
                .atom;
            let composited =
                conn.get_selection_owner(cm).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.owner != 0);
            let argb = composited
                .then(|| {
                    screen.allowed_depths.iter().filter(|d| d.depth == 32).find_map(|d| {
                        d.visuals
                            .iter()
                            .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
                            .map(|v| v.visual_id)
                    })
                })
                .flatten();
            let window = conn.generate_id().map_err(|e| e.to_string())?;
            let (depth, visual, colormap) = match argb {
                Some(visual) => {
                    let cmap = conn.generate_id().map_err(|e| e.to_string())?;
                    conn.create_colormap(xproto::ColormapAlloc::NONE, cmap, root, visual)
                        .map_err(|e| e.to_string())?;
                    (32, visual, cmap)
                }
                None => (screen.root_depth, screen.root_visual, screen.default_colormap),
            };
            let aux = xproto::CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0)
                .border_pixel(0)
                .colormap(colormap)
                .event_mask(xproto::EventMask::EXPOSURE);
            conn.create_window(
                depth,
                window,
                root,
                x,
                y,
                w,
                h,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                visual,
                &aux,
            )
            .map_err(|e| e.to_string())?;
            conn.change_property8(
                xproto::PropMode::REPLACE,
                window,
                xproto::AtomEnum::WM_NAME,
                xproto::AtomEnum::STRING,
                b"Knit presenter",
            )
            .map_err(|e| e.to_string())?;
            // Clicks go through: an empty input region.
            conn.shape_rectangles(
                shape::SO::SET,
                shape::SK::INPUT,
                xproto::ClipOrdering::UNSORTED,
                window,
                0,
                0,
                &[],
            )
            .map_err(|e| format!("SHAPE: {e}"))?;
            let gc = conn.generate_id().map_err(|e| e.to_string())?;
            conn.create_gc(gc, window, &xproto::CreateGCAux::new()).map_err(|e| e.to_string())?;
            let lsb_first = conn.setup().bitmap_format_bit_order == ImageOrder::LSB_FIRST;
            let mask = if argb.is_none() {
                let pixmap = conn.generate_id().map_err(|e| e.to_string())?;
                conn.create_pixmap(1, pixmap, window, w, h).map_err(|e| e.to_string())?;
                let mgc = conn.generate_id().map_err(|e| e.to_string())?;
                conn.create_gc(mgc, pixmap, &xproto::CreateGCAux::new()).map_err(|e| e.to_string())?;
                let row = (usize::from(w)).div_ceil(32) * 4;
                Some((pixmap, mgc, vec![0u8; row * usize::from(h)]))
            } else {
                None
            };
            conn.flush().map_err(|e| e.to_string())?;
            Ok(Screen {
                conn,
                window,
                gc,
                depth,
                x,
                y,
                w,
                h,
                mask,
                mapped: false,
                last_raise: Instant::now(),
                lsb_first,
            })
        }

        pub fn backend(&self) -> &'static str {
            if self.mask.is_some() { "x11-shaped" } else { "x11-argb" }
        }

        fn raise(&mut self) -> Result<(), String> {
            let aux = xproto::ConfigureWindowAux::new()
                .stack_mode(xproto::StackMode::ABOVE)
                .x(i32::from(self.x))
                .y(i32::from(self.y));
            self.conn.configure_window(self.window, &aux).map_err(|e| e.to_string())?;
            self.last_raise = Instant::now();
            Ok(())
        }
    }

    impl Surface for Screen {
        fn size(&self) -> (u32, u32) {
            (u32::from(self.w), u32::from(self.h))
        }

        fn show(&mut self, frame: &Pixmap, r: Rect) -> Result<(), String> {
            let fw = frame.width() as usize;
            let src = frame.data();
            let (rw, rh) = ((r.x1 - r.x0) as usize, (r.y1 - r.y0) as usize);
            let shaped = self.mask.is_some();
            // BGRA, premultiplied for the 32-bit visual; plain colour where the window is shaped.
            let mut out = Vec::with_capacity(rw * rh * 4);
            for y in r.y0 as usize..r.y1 as usize {
                for x in r.x0 as usize..r.x1 as usize {
                    let i = (y * fw + x) * 4;
                    let (rr, g, b, a) = (src[i], src[i + 1], src[i + 2], src[i + 3]);
                    if shaped && a > 0 {
                        let un =
                            |c: u8| ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                        out.extend_from_slice(&[un(b), un(g), un(rr), 255]);
                    } else {
                        out.extend_from_slice(&[b, g, rr, a]);
                    }
                }
            }
            // Requests are limited in size: send at most ~1 MB of rows at a time.
            let rows_per = (1_000_000 / (rw * 4)).max(1);
            for (k, chunk) in out.chunks(rows_per * rw * 4).enumerate() {
                let rows = chunk.len() / (rw * 4);
                self.conn
                    .put_image(
                        ImageFormat::Z_PIXMAP,
                        self.window,
                        self.gc,
                        rw as u16,
                        rows as u16,
                        r.x0 as i16,
                        (r.y0 as usize + k * rows_per) as i16,
                        0,
                        self.depth,
                        chunk,
                    )
                    .map_err(|e| e.to_string())?;
            }
            if let Some((pixmap, mgc, bits)) = self.mask.as_mut() {
                let row = usize::from(self.w).div_ceil(32) * 4;
                for y in r.y0 as usize..r.y1 as usize {
                    for x in r.x0 as usize..r.x1 as usize {
                        let on = src[(y * fw + x) * 4 + 3] > 40;
                        let byte = &mut bits[y * row + x / 8];
                        let bit = if self.lsb_first { 1 << (x % 8) } else { 0x80 >> (x % 8) };
                        if on {
                            *byte |= bit;
                        } else {
                            *byte &= !bit;
                        }
                    }
                }
                let rows_per = (1_000_000 / row).max(1);
                let (y0, y1) = (r.y0 as usize, r.y1 as usize);
                let mut y = y0;
                while y < y1 {
                    let n = rows_per.min(y1 - y);
                    self.conn
                        .put_image(
                            ImageFormat::Z_PIXMAP,
                            *pixmap,
                            *mgc,
                            self.w,
                            n as u16,
                            0,
                            y as i16,
                            0,
                            1,
                            &bits[y * row..(y + n) * row],
                        )
                        .map_err(|e| e.to_string())?;
                    y += n;
                }
                self.conn
                    .shape_mask(shape::SO::SET, shape::SK::BOUNDING, self.window, 0, 0, *pixmap)
                    .map_err(|e| e.to_string())?;
            }
            if !self.mapped {
                self.conn.map_window(self.window).map_err(|e| e.to_string())?;
                self.mapped = true;
                self.raise()?;
            } else if self.last_raise.elapsed() > Duration::from_millis(500) {
                // A slideshow going full screen may stack above us: stay on top.
                self.raise()?;
            }
            self.conn.flush().map_err(|e| e.to_string())
        }

        fn hide(&mut self) -> Result<(), String> {
            if self.mapped {
                self.conn.unmap_window(self.window).map_err(|e| e.to_string())?;
                self.mapped = false;
            }
            self.conn.flush().map_err(|e| e.to_string())
        }

        fn poll(&mut self) -> bool {
            let mut redraw = false;
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                if let Event::Expose(_) = event {
                    redraw = true;
                }
            }
            redraw
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let c = p.pixel(x, y).unwrap();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }

    fn ink(s: &mut Scene, x: u32, y: u32) -> [u8; 4] {
        s.fresh();
        px(&s.ink, x, y)
    }

    fn style(s: &mut Scene, color: [u8; 3], shape: Shape) {
        s.apply(Msg::Style(Brush { color, shape, ..Brush::default() }));
    }

    #[test]
    fn spotlight_and_magnifier() {
        let mut s = Scene::new(400, 200);
        let at = |x: f32, mark| Msg::Pointer { x, y: 0.5, mark };
        let r = s.apply(at(0.25, Mark::Spot)).unwrap().clamp(400, 200).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (0, 0, 400, 200), "the whole screen goes dark");
        s.compose(r);
        assert_eq!((px(&s.frame, 100, 100)[3], px(&s.frame, 300, 100)[3]), (0, 190));
        // A small move draws the circles only, and leaves no trace.
        let r = s.apply(at(0.3, Mark::Spot)).unwrap().clamp(400, 200).unwrap();
        assert!(r.x1 < 200, "{r:?}");
        s.compose(r);
        assert_eq!((px(&s.frame, 120, 100)[3], px(&s.frame, 70, 100)[3]), (0, 190));
        let r = s.apply(Msg::PointerHide).unwrap().clamp(400, 200).unwrap();
        s.compose(r);
        assert_eq!(px(&s.frame, 300, 100)[3], 0);
        // Twice as large: what was 10 to the right of the middle is 20 to the right.
        let mut shot = Pixmap::new(800, 400).unwrap(); // a screen at 200%
        let mut red = Paint::default();
        red.set_color_rgba8(255, 0, 0, 255);
        let spot = tiny_skia::Rect::from_xywh(412.0, 192.0, 16.0, 16.0).unwrap();
        shot.fill_rect(spot, &red, Transform::identity(), None);
        s.lens = Some(shot);
        let r = s.apply(at(0.5, Mark::Lens(2.0))).unwrap().clamp(400, 200).unwrap();
        s.compose(r);
        assert_eq!((px(&s.frame, 220, 100)[0], px(&s.frame, 205, 100)[0]), (255, 0));
    }

    #[test]
    fn pointer_and_ink_land_where_expected() {
        let mut s = Scene::new(400, 200);
        let r = s.apply(Msg::Pointer { x: 0.25, y: 0.5, mark: Mark::Dot }).unwrap();
        s.compose(r.clamp(400, 200).unwrap());
        assert_eq!(px(&s.frame, 100, 100)[0], 255);
        assert_eq!(px(&s.frame, 300, 100)[3], 0);
        // A 100x100 pad maps to the centred 200x200 square: pad (50, 50) is screen (200, 100).
        s.apply(Msg::InkBegin { width: 100.0, height: 100.0 });
        for x in [10.0, 50.0, 90.0] {
            let r = s
                .apply(Msg::Ink { x, y: 50.0, pressure: 1.0, tool: Tool::Pen, touching: true, active: true })
                .unwrap();
            s.compose(r.clamp(400, 200).unwrap());
        }
        assert!(px(&s.frame, 200, 100)[3] > 200, "ink at the pad's centre");
        assert_eq!(px(&s.frame, 200, 20)[3], 0);
        let r = s
            .apply(Msg::Ink {
                x: 50.0,
                y: 50.0,
                pressure: 1.0,
                tool: Tool::Rubber,
                touching: true,
                active: true,
            })
            .unwrap();
        s.compose(r.clamp(400, 200).unwrap());
        assert_eq!(ink(&mut s, 200, 100)[3], 0, "rubbed out");
        s.apply(Msg::InkEnd);
        assert!(s.visible(), "the pointer is still up");
        s.apply(Msg::PointerHide);
        assert!(!s.visible());
    }

    #[test]
    fn board_undo_redo_shapes_background_pages() {
        let mut s = Scene::new(200, 200);
        s.apply(Msg::InkBegin { width: 200.0, height: 200.0 });
        let pen = |s: &mut Scene, x: f32, y: f32, touching: bool| {
            s.apply(Msg::Ink { x, y, pressure: 1.0, tool: Tool::Pen, touching, active: true });
        };
        style(&mut s, [0, 0, 255], Shape::Free);
        pen(&mut s, 20.0, 20.0, true);
        pen(&mut s, 60.0, 20.0, true);
        pen(&mut s, 60.0, 20.0, false);
        assert_eq!(ink(&mut s, 40, 20)[2], 255, "blue ink");
        s.apply(Msg::Undo);
        assert_eq!(ink(&mut s, 40, 20)[3], 0, "undone");
        s.apply(Msg::Redo);
        assert!(ink(&mut s, 40, 20)[3] > 200, "redone");
        // A rectangle dragged from (100,100) to (150,150): its edge, not its middle.
        style(&mut s, [255, 0, 0], Shape::Rect);
        pen(&mut s, 100.0, 100.0, true);
        pen(&mut s, 150.0, 150.0, true);
        assert_eq!(ink(&mut s, 100, 125)[3], 0, "only previewed while dragging");
        pen(&mut s, 150.0, 150.0, false);
        assert!(ink(&mut s, 100, 125)[3] > 100, "edge drawn on release");
        assert_eq!(ink(&mut s, 125, 125)[3], 0, "hollow");
        // A white board under the ink.
        s.apply(Msg::Background(Background::White, Paper::Plain));
        s.compose(s.all());
        assert_eq!(px(&s.frame, 190, 190), [255, 255, 255, 255]);
        assert_eq!(px(&s.frame, 45, 190), [255, 255, 255, 255], "no grid");
        // The grid goes on either board, under the ink. Its first line is at the edge.
        for (board, fill) in [(Background::White, 255), (Background::Black, 17)] {
            s.apply(Msg::Background(board, Paper::Grid));
            s.compose(s.all());
            assert_eq!(px(&s.frame, 190, 190), [fill, fill, fill, 255], "{board:?} between the lines");
            assert_ne!(px(&s.frame, 45, 190), [fill, fill, fill, 255], "{board:?} on a line");
            assert_eq!(px(&s.frame, 40, 20)[2], 255, "{board:?} under the ink");
        }
        // Clear, then undo the clear.
        s.apply(Msg::InkClear);
        assert_eq!(ink(&mut s, 40, 20)[3], 0);
        s.apply(Msg::Undo);
        assert!(ink(&mut s, 40, 20)[3] > 200, "clear undone");
        // A new page is empty and keeps the background; going back shows the first.
        s.apply(Msg::Page(PageAction::New));
        assert_eq!((s.page, s.pages.len()), (1, 2));
        assert_eq!(ink(&mut s, 40, 20)[3], 0);
        s.fresh();
        assert!(s.base.is_some());
        assert_eq!((s.pages[1].background, s.pages[1].paper), (Background::Black, Paper::Grid));
        s.apply(Msg::Page(PageAction::Previous));
        assert!(ink(&mut s, 40, 20)[3] > 200);
    }

    #[test]
    fn picking_moving_and_the_whole_eraser() {
        let mut s = Scene::new(200, 200);
        s.apply(Msg::InkBegin { width: 200.0, height: 200.0 });
        let draw = |s: &mut Scene, tool: Tool, points: &[Pt]| {
            for (i, p) in points.iter().chain(points.last()).enumerate() {
                let touching = i < points.len();
                s.apply(Msg::Ink { x: p.0, y: p.1, pressure: 1.0, tool, touching, active: true });
            }
        };
        draw(&mut s, Tool::Pen, &[(40.0, 40.0), (60.0, 40.0), (80.0, 40.0)]);
        s.apply(Msg::Style(Brush { select: true, ..Brush::default() }));
        // Around it, then dragged down by 100.
        draw(&mut s, Tool::Pen, &[(20.0, 20.0), (100.0, 20.0), (100.0, 60.0), (20.0, 60.0)]);
        assert_eq!(s.picked, [0]);
        draw(&mut s, Tool::Pen, &[(60.0, 40.0), (60.0, 90.0), (60.0, 140.0)]);
        assert_eq!((ink(&mut s, 60, 40)[3], ink(&mut s, 60, 140)[3]), (0, 255));
        // On a board moved by half of it, the pen still draws where it is.
        s.apply(Msg::Background(Background::White, Paper::Plain));
        s.apply(Msg::Camera { s: 2.0, x: -100.0, y: -100.0 });
        assert_eq!(ink(&mut s, 20, 180)[3], 255, "what was at 60, 140");
        s.apply(Msg::Style(Brush { whole: true, ..Brush::default() }));
        draw(&mut s, Tool::Pen, &[(150.0, 20.0), (190.0, 20.0)]);
        assert_eq!(ink(&mut s, 170, 20)[3], 255);
        assert_eq!(s.view().unwrap().1, Shift { s: 2.0, x: -100.0, y: -100.0 });
        // One touch takes the whole stroke, and undo brings it back.
        draw(&mut s, Tool::Rubber, &[(20.0, 180.0)]);
        assert_eq!((ink(&mut s, 50, 180)[3], ink(&mut s, 170, 20)[3]), (0, 255));
        s.apply(Msg::Undo);
        assert_eq!(ink(&mut s, 50, 180)[3], 255);
        assert_eq!(s.strokes, 5);
    }
}
