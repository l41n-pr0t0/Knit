//! The drawing board's pages (ADR-080): what is on them, how it is drawn, and the files it is kept
//! in. Everything stays an object: undo, moving and erasing whole strokes only add to the list of
//! what was done, and the page is drawn again from it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke,
    Transform,
};

pub type Pt = (f32, f32);

/// What a pen stroke becomes: free ink or a shape dragged from where it went down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Free,
    Line,
    Rect,
    Circle,
    Arrow,
    Triangle,
    Diamond,
    Star,
}

/// What is under the ink: the screen itself, a plain board, or a screenshot frozen to draw on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    #[default]
    None,
    White,
    Black,
    Screen,
}

/// The lines of a white or black board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    #[default]
    Plain,
    Grid,
    Lines,
    Dots,
}

impl Paper {
    pub fn name(self) -> &'static str {
        match self {
            Paper::Plain => "plain",
            Paper::Grid => "grid",
            Paper::Lines => "lines",
            Paper::Dots => "dots",
        }
    }
    pub fn named(name: &str) -> Paper {
        [Paper::Grid, Paper::Lines, Paper::Dots].into_iter().find(|p| p.name() == name).unwrap_or_default()
    }
}

/// How the next stroke looks, and what the pen and the eraser do.
#[derive(Debug, Clone, PartialEq)]
pub struct Brush {
    pub color: [u8; 3],
    /// 1 is normal.
    pub size: f32,
    pub shape: Shape,
    /// 1 covers what is under it.
    pub opacity: f32,
    /// A highlighter: wide, and the same width however hard it is pressed.
    pub marker: bool,
    /// Shapes are filled.
    pub fill: bool,
    /// The eraser takes whole strokes.
    pub whole: bool,
    /// The pen goes around things to pick them, and moves what it picked.
    pub select: bool,
}

pub const YELLOW: [u8; 3] = [255, 214, 10];

impl Default for Brush {
    fn default() -> Self {
        Brush {
            color: YELLOW,
            size: 1.0,
            shape: Shape::Free,
            opacity: 1.0,
            marker: false,
            fill: false,
            whole: false,
            select: false,
        }
    }
}

/// An area in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn around(x: f32, y: f32, r: f32) -> Rect {
        Rect {
            x0: (x - r).floor() as i32,
            y0: (y - r).floor() as i32,
            x1: (x + r).ceil() as i32,
            y1: (y + r).ceil() as i32,
        }
    }
    pub fn union(self, o: Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    pub fn clamp(self, w: u32, h: u32) -> Option<Rect> {
        let r = Rect {
            x0: self.x0.max(0),
            y0: self.y0.max(0),
            x1: self.x1.min(w as i32),
            y1: self.y1.min(h as i32),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }
    pub fn grown(self, by: i32) -> Rect {
        Rect { x0: self.x0 - by, y0: self.y0 - by, x1: self.x1 + by, y1: self.y1 + by }
    }
    pub fn has(self, p: Pt) -> bool {
        p.0 >= self.x0 as f32 && p.0 <= self.x1 as f32 && p.1 >= self.y0 as f32 && p.1 <= self.y1 as f32
    }
}

/// Where something was moved to: times `s`, then plus `x`, `y`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    pub s: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for Shift {
    fn default() -> Self {
        Shift::NONE
    }
}

impl Shift {
    pub const NONE: Shift = Shift { s: 1.0, x: 0.0, y: 0.0 };
    pub fn of(self, p: Pt) -> Pt {
        (p.0 * self.s + self.x, p.1 * self.s + self.y)
    }
    /// This one, then [next].
    pub fn then(self, next: Shift) -> Shift {
        let (x, y) = next.of((self.x, self.y));
        Shift { s: self.s * next.s, x, y }
    }
    pub fn inverse(self) -> Shift {
        Shift { s: 1.0 / self.s, x: -self.x / self.s, y: -self.y / self.s }
    }
    /// The same move, for things that [m] has been done to.
    pub fn seen_through(self, m: Shift) -> Shift {
        m.inverse().then(self).then(m)
    }
    pub fn transform(self) -> Transform {
        Transform::from_row(self.s, 0.0, 0.0, self.s, self.x, self.y)
    }
}

fn opaque() -> f32 {
    1.0
}

/// One thing done on a page, in screen pixels, kept so it can be undone and drawn again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Item {
    /// Points with the width there; erasing clears the ink under it.
    Stroke {
        color: [u8; 3],
        #[serde(default = "opaque")]
        opacity: f32,
        #[serde(default)]
        erase: bool,
        points: Vec<(f32, f32, f32)>,
    },
    Shape {
        shape: Shape,
        color: [u8; 3],
        #[serde(default = "opaque")]
        opacity: f32,
        #[serde(default)]
        fill: bool,
        width: f32,
        from: Pt,
        to: Pt,
    },
    Image {
        x: f32,
        y: f32,
        w: f32,
        pix: Arc<Picture>,
        /// A page of a document: under the ink, and nothing picks, erases or clears it.
        #[serde(default)]
        locked: bool,
    },
    /// Wipes what came before it; undoing it brings that back.
    Clear,
    /// Takes these away, by their place in the page's list.
    Hide(Vec<usize>),
    Move(Vec<usize>, Shift),
}

/// A picture on a page. It is kept as its PNG in a file of its own, and decoded while its page shows.
#[derive(Debug, Serialize, Deserialize)]
pub struct Picture {
    /// Made from what is in it; part of the file's name.
    name: String,
    pub w: u32,
    pub h: u32,
    #[serde(skip)]
    png: Vec<u8>,
    #[serde(skip)]
    pix: Mutex<Option<Arc<Pixmap>>>,
}

impl PartialEq for Picture {
    fn eq(&self, o: &Picture) -> bool {
        self.name == o.name
    }
}

impl Picture {
    pub fn new(png: Vec<u8>) -> Option<Arc<Picture>> {
        use std::hash::{Hash, Hasher};
        let pix = Pixmap::decode_png(&png).ok()?;
        let mut hash = std::hash::DefaultHasher::new();
        png.hash(&mut hash);
        let (name, w, h) = (format!("{:016x}", hash.finish()), pix.width(), pix.height());
        Some(Arc::new(Picture { name, w, h, png, pix: Mutex::new(Some(Arc::new(pix))) }))
    }
    pub fn pixels(&self) -> Option<Arc<Pixmap>> {
        let mut pix = self.pix.lock().ok()?;
        if pix.is_none() {
            *pix = Pixmap::decode_png(&self.png).ok().map(Arc::new);
        }
        pix.clone()
    }
    fn forget(&self) {
        if let Ok(mut p) = self.pix.lock() {
            *p = None;
        }
    }
}

fn paint(color: [u8; 3]) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Paint::default() };
    p.set_color_rgba8(color[0], color[1], color[2], 255);
    p
}

fn round(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

fn middle(a: (f32, f32, f32), b: (f32, f32, f32)) -> (f32, f32, f32) {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0, (a.2 + b.2) / 2.0)
}

/// The piece of a stroke around [b], between its neighbours [a] and [c]: a curve from middle to
/// middle, so the points don't show as corners. At the ends of a stroke [a] or [c] is [b] itself.
pub fn piece(
    p: &mut Pixmap,
    color: [u8; 3],
    erase: bool,
    a: (f32, f32, f32),
    b: (f32, f32, f32),
    c: (f32, f32, f32),
    t: Transform,
) -> Rect {
    let from = if a == b { b } else { middle(a, b) };
    let to = if c == b { b } else { middle(b, c) };
    let mut pb = PathBuilder::new();
    pb.move_to(from.0, from.1);
    pb.quad_to(b.0, b.1, to.0 + 0.01, to.1);
    if let Some(path) = pb.finish() {
        let mut ink = paint(color);
        if erase {
            ink.blend_mode = tiny_skia::BlendMode::Clear;
        }
        p.stroke_path(&path, &ink, &round(b.2), t, None);
    }
    let r = a.2.max(b.2).max(c.2);
    Rect::around(a.0, a.1, r).union(Rect::around(b.0, b.1, r)).union(Rect::around(c.0, c.1, r))
}

/// The corners of a shape and whether the last joins the first; a circle as many of them.
fn outline(shape: Shape, from: Pt, to: Pt) -> (Vec<Pt>, bool) {
    let (l, t) = (from.0.min(to.0), from.1.min(to.1));
    let (r, b) = (from.0.max(to.0).max(l + 1.0), from.1.max(to.1).max(t + 1.0));
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    let round = |n: usize, radius: &dyn Fn(usize) -> f32| {
        (0..n)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2;
                (cx + (r - l) / 2.0 * radius(i) * a.cos(), cy + (b - t) / 2.0 * radius(i) * a.sin())
            })
            .collect::<Vec<_>>()
    };
    match shape {
        Shape::Free | Shape::Line | Shape::Arrow => (vec![from, to], false),
        Shape::Rect => (vec![(l, t), (r, t), (r, b), (l, b)], true),
        Shape::Triangle => (vec![(cx, t), (r, b), (l, b)], true),
        Shape::Diamond => (vec![(cx, t), (r, cy), (cx, b), (l, cy)], true),
        Shape::Circle => (round(48, &|_| 1.0), true),
        Shape::Star => (round(10, &|i| if i % 2 == 0 { 1.0 } else { 0.45 }), true),
    }
}

fn shape_path(shape: Shape, from: Pt, to: Pt, width: f32) -> Option<tiny_skia::Path> {
    if shape == Shape::Circle {
        let (l, t) = (from.0.min(to.0), from.1.min(to.1));
        let (r, b) = (from.0.max(to.0).max(l + 1.0), from.1.max(to.1).max(t + 1.0));
        return PathBuilder::from_oval(tiny_skia::Rect::from_ltrb(l, t, r, b)?);
    }
    let (points, closed) = outline(shape, from, to);
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].0, points[0].1);
    for p in &points[1..] {
        pb.line_to(p.0 + 0.01, p.1);
    }
    if closed {
        pb.close();
    }
    if shape == Shape::Arrow {
        let angle = (to.1 - from.1).atan2(to.0 - from.0);
        let head = (width * 4.0).max(16.0);
        for side in [-0.45f32, 0.45] {
            pb.move_to(to.0, to.1);
            pb.line_to(to.0 - head * (angle + side).cos(), to.1 - head * (angle + side).sin());
        }
    }
    pb.finish()
}

fn far(a: Pt, b: Pt, p: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

fn inside(lasso: &[Pt], p: Pt) -> bool {
    let mut odd = false;
    for (i, &a) in lasso.iter().enumerate() {
        let b = lasso[(i + lasso.len() - 1) % lasso.len()];
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            odd = !odd;
        }
    }
    odd
}

impl Item {
    /// Whether it is something on the page, and not something done to others.
    fn is_thing(&self) -> bool {
        matches!(self, Item::Stroke { .. } | Item::Shape { .. } | Item::Image { .. })
    }

    pub fn locked(&self) -> bool {
        matches!(self, Item::Image { locked: true, .. })
    }

    pub fn translucent(&self) -> bool {
        matches!(self, Item::Stroke { opacity, .. } | Item::Shape { opacity, .. } if *opacity < 1.0)
    }

    /// The same thing, moved.
    fn moved(&self, m: Shift) -> Item {
        let mut item = self.clone();
        match &mut item {
            Item::Stroke { points, .. } => {
                for p in points {
                    let (x, y) = m.of((p.0, p.1));
                    *p = (x, y, p.2 * m.s);
                }
            }
            Item::Shape { width, from, to, .. } => {
                (*width, *from, *to) = (*width * m.s, m.of(*from), m.of(*to))
            }
            Item::Image { x, y, w, .. } => {
                (*x, *y) = m.of((*x, *y));
                *w *= m.s;
            }
            _ => {}
        }
        item
    }

    /// Its corners and points, and half the width of its line.
    fn points(&self) -> (Vec<Pt>, bool, f32) {
        match self {
            Item::Stroke { points, .. } => (
                points.iter().map(|p| (p.0, p.1)).collect(),
                false,
                points.iter().fold(0.0f32, |m, p| m.max(p.2)) / 2.0,
            ),
            Item::Shape { shape, from, to, width, .. } => {
                let (points, closed) = outline(*shape, *from, *to);
                (points, closed, *width / 2.0)
            }
            Item::Image { x, y, w, pix, .. } => {
                let h = w * pix.h as f32 / pix.w.max(1) as f32;
                (vec![(*x, *y), (x + w, *y), (x + w, y + h), (*x, y + h)], true, 0.0)
            }
            _ => (Vec::new(), false, 0.0),
        }
    }

    pub fn bounds(&self) -> Option<Rect> {
        let (points, _, half) = self.points();
        let extra = match self {
            Item::Shape { shape: Shape::Arrow, width, .. } => (width * 4.0).max(16.0),
            _ => 0.0,
        };
        points.iter().map(|p| Rect::around(p.0, p.1, half + extra + 2.0)).reduce(Rect::union)
    }

    /// Whether an eraser of this radius touches it at [p].
    fn touched(&self, p: Pt, radius: f32) -> bool {
        let (points, closed, half) = self.points();
        let filled = matches!(self, Item::Image { .. } | Item::Shape { fill: true, .. });
        if (filled && inside(&points, p))
            || (points.len() == 1 && far(points[0], points[0], p) <= radius + half)
        {
            return true;
        }
        let joined = points.windows(2).map(|w| (w[0], w[1]));
        let last = closed.then(|| (points[points.len() - 1], points[0]));
        joined.chain(last).any(|(a, b)| far(a, b, p) <= radius + half)
    }

    fn lassoed(&self, lasso: &[Pt]) -> bool {
        let (points, ..) = self.points();
        let n = points.iter().filter(|p| inside(lasso, **p)).count();
        n > 0 && n * 2 >= points.len()
    }

    /// Draws it on [p], moved by [m].
    pub fn render(&self, p: &mut Pixmap, m: Shift) {
        let t = m.transform();
        if self.translucent() {
            // As one piece, so that it isn't darker where it crosses itself.
            let Some(r) = self.moved(m).bounds().and_then(|r| r.clamp(p.width(), p.height())) else { return };
            let Some(mut layer) = Pixmap::new((r.x1 - r.x0) as u32, (r.y1 - r.y0) as u32) else { return };
            let mut whole = self.clone();
            let (Item::Stroke { opacity, .. } | Item::Shape { opacity, .. }) = &mut whole else { return };
            let opacity = std::mem::replace(opacity, 1.0);
            whole.render(&mut layer, m.then(Shift { s: 1.0, x: -r.x0 as f32, y: -r.y0 as f32 }));
            let over = PixmapPaint { opacity, ..PixmapPaint::default() };
            p.draw_pixmap(r.x0, r.y0, layer.as_ref(), &over, Transform::identity(), None);
            return;
        }
        match self {
            Item::Stroke { color, erase, points, .. } => {
                for i in 0..points.len() {
                    let (a, c) = (points[i.saturating_sub(1)], points[(i + 1).min(points.len() - 1)]);
                    piece(p, *color, *erase, a, points[i], c, t);
                }
            }
            Item::Shape { shape, color, width, from, to, fill, .. } => {
                let Some(path) = shape_path(*shape, *from, *to, *width) else { return };
                if *fill && !matches!(shape, Shape::Line | Shape::Arrow) {
                    p.fill_path(&path, &paint(*color), FillRule::Winding, t, None);
                }
                p.stroke_path(&path, &paint(*color), &round(*width), t, None);
            }
            Item::Image { x, y, w, pix, .. } => {
                let Some(pix) = pix.pixels() else { return };
                let s = w / pix.width() as f32;
                let how = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
                p.draw_pixmap(
                    0,
                    0,
                    (*pix).as_ref(),
                    &how,
                    Transform::from_row(s, 0.0, 0.0, s, *x, *y).post_concat(t),
                    None,
                );
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub items: Vec<Item>,
    #[serde(skip)]
    pub undone: Vec<Item>,
    pub background: Background,
    #[serde(default)]
    pub paper: Paper,
    /// The frozen screen under a Screen background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<Arc<Picture>>,
    /// Which part of a white or black board shows; it has no edges.
    #[serde(default)]
    pub camera: Shift,
}

impl Page {
    /// Adds what was just done; what was undone before is gone with it.
    pub fn push(&mut self, item: Item) {
        self.items.push(item);
        self.undone.clear();
    }

    /// A white or black board, which can be moved around on.
    pub fn plain(&self) -> bool {
        matches!(self.background, Background::White | Background::Black)
    }

    pub fn camera(&self) -> Shift {
        if self.plain() { self.camera } else { Shift::NONE }
    }

    /// What is on the page now, and where, the top one last; [doing] is done but not finished.
    pub fn things<'a>(&'a self, doing: Option<&'a Item>) -> Vec<(usize, &'a Item, Shift)> {
        let from = self.items.iter().rposition(|i| matches!(i, Item::Clear)).map_or(0, |i| i + 1);
        let mut all: Vec<(usize, &Item, Shift)> = Vec::new();
        for (i, item) in self.items.iter().enumerate().chain(doing.map(|d| (usize::MAX, d))) {
            match item {
                _ if i < from && !item.locked() => {}
                Item::Hide(gone) => all.retain(|t| !gone.contains(&t.0)),
                // To the top, or an eraser used there before would cut them.
                Item::Move(which, by) => {
                    let (moved, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| which.contains(&t.0));
                    all = rest;
                    all.extend(moved.into_iter().map(|(i, item, m)| (i, item, m.then(*by))));
                }
                _ if item.is_thing() && i != usize::MAX => all.push((i, item, Shift::NONE)),
                _ => {}
            }
        }
        all
    }

    /// Frees the decoded pictures of a page that no longer shows.
    pub fn forget(&self) {
        for item in self.items.iter().chain(&self.undone) {
            if let Item::Image { pix, .. } = item {
                pix.forget();
            }
        }
        if let Some(s) = &self.shot {
            s.forget();
        }
    }

    /// Everything an eraser touches at [p], for [Item::Hide].
    pub fn at(&self, p: Pt, radius: f32, doing: Option<&Item>) -> Vec<usize> {
        let things = self.things(doing).into_iter();
        things
            .filter(|(_, i, m)| {
                !i.locked()
                    && !matches!(i, Item::Stroke { erase: true, .. })
                    && i.moved(*m).touched(p, radius)
            })
            .map(|t| t.0)
            .collect()
    }

    /// What lies inside the line drawn around it. What was rubbed out of it comes along.
    pub fn within(&self, lasso: &[Pt]) -> Vec<usize> {
        let found: Vec<_> = self
            .things(None)
            .into_iter()
            .filter(|(_, i, m)| !i.locked() && i.moved(*m).lassoed(lasso))
            .collect();
        let only_rubber = found.iter().all(|(_, i, _)| matches!(i, Item::Stroke { erase: true, .. }));
        if only_rubber { Vec::new() } else { found.into_iter().map(|t| t.0).collect() }
    }

    pub fn bounds(&self, which: &[usize], doing: Option<&Item>) -> Option<Rect> {
        let things = self
            .things(doing)
            .into_iter()
            .filter(|(i, item, _)| which.contains(i) && !matches!(item, Item::Stroke { erase: true, .. }));
        things.filter_map(|(_, item, m)| item.moved(m).bounds()).reduce(Rect::union)
    }

    /// Copies of these, moved by [by]; returns their places.
    pub fn duplicate(&mut self, which: &[usize], by: Shift) -> Vec<usize> {
        let copies: Vec<Item> = self
            .things(None)
            .into_iter()
            .filter(|t| which.contains(&t.0))
            .map(|(_, i, m)| i.moved(m.then(by)))
            .collect();
        let first = self.items.len();
        copies.into_iter().for_each(|c| self.push(c));
        (first..self.items.len()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.things(None).is_empty()
    }

    /// The ink alone, moved by [m], on [w] x [h] pixels.
    pub fn ink(&self, w: u32, h: u32, m: Shift, doing: Option<&Item>) -> Option<Pixmap> {
        let mut p = Pixmap::new(w.max(1), h.max(1))?;
        for (_, item, by) in self.things(doing) {
            // Documents are under the ink (see `base`), unless the screen shows there.
            if item.locked() && self.background != Background::None {
                continue;
            }
            item.render(&mut p, by.then(m));
        }
        Some(p)
    }

    /// The whole page as a picture, at most [max] pixels wide or high: the screen's w x h and what
    /// was drawn outside it. See-through where there is no background.
    pub fn picture(&self, w: u32, h: u32, max: u32) -> Option<Pixmap> {
        let screen = Rect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 };
        let drawn = self.drawn().filter(|_| self.plain()).map(|r| r.grown(24));
        self.part(drawn.map_or(screen, |r| r.union(screen)), max)
    }

    /// A small picture for the list: what was drawn, without the empty rest.
    fn thumb(&self, w: u32, h: u32) -> Option<Pixmap> {
        // A few letters don't fill it.
        let least = w.min(h) as i32 / 2;
        let all = if self.background == Background::Screen { None } else { self.drawn() };
        let r = all.map_or(Rect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 }, |r| {
            let side = |a: i32, b: i32| (least - (b - a)).max(40) / 2;
            let (x, y) = (side(r.x0, r.x1), side(r.y0, r.y1));
            Rect { x0: r.x0 - x, y0: r.y0 - y, x1: r.x1 + x, y1: r.y1 + y }
        });
        self.part(r, THUMB)
    }

    fn drawn(&self) -> Option<Rect> {
        self.things(None).iter().filter_map(|(_, i, m)| i.moved(*m).bounds()).reduce(Rect::union)
    }

    fn part(&self, r: Rect, max: u32) -> Option<Pixmap> {
        let (rw, rh) = ((r.x1 - r.x0) as f32, (r.y1 - r.y0) as f32);
        let s = (max as f32 / rw.max(rh)).min(1.0);
        let (pw, ph) = ((rw * s).max(1.0) as u32, (rh * s).max(1.0) as u32);
        let m = Shift { s, x: -r.x0 as f32 * s, y: -r.y0 as f32 * s };
        let mut out = self.base(pw, ph, m).or_else(|| Pixmap::new(pw, ph))?;
        out.draw_pixmap(
            0,
            0,
            self.ink(pw, ph, m, None)?.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        Some(out)
    }

    /// What is under the ink, moved by [m], or `None` where the screen shows through.
    pub fn base(&self, w: u32, h: u32, m: Shift) -> Option<Pixmap> {
        let (fill, line) = match self.background {
            Background::None => return None,
            Background::Screen => return self.shot.as_ref().and_then(|s| scaled(&*s.pixels()?, w, h)),
            Background::Black => ([17, 17, 17], [58, 64, 74]),
            Background::White => ([255, 255, 255], [205, 215, 230]),
        };
        let mut b = Pixmap::new(w.max(1), h.max(1))?;
        b.fill(Color::from_rgba8(fill[0], fill[1], fill[2], 255));
        let mut step = PAPER_STEP * m.s;
        while step < 9.0 {
            step *= 2.0;
        }
        let (wide, high) = (w as f32, h as f32);
        let steps = |start: f32, to: f32| {
            (0..).map(move |i| start.rem_euclid(step) + i as f32 * step).take_while(move |v| *v < to)
        };
        let mut pb = PathBuilder::new();
        if self.paper == Paper::Grid {
            for x in steps(m.x, wide) {
                pb.move_to(x, 0.0);
                pb.line_to(x, high);
            }
        }
        if matches!(self.paper, Paper::Grid | Paper::Lines) {
            for y in steps(m.y, high) {
                pb.move_to(0.0, y);
                pb.line_to(wide, y);
            }
        }
        if self.paper == Paper::Dots {
            for y in steps(m.y, high) {
                for x in steps(m.x, wide) {
                    pb.push_circle(x, y, (step / 16.0).max(1.0));
                }
            }
        }
        if let Some(path) = pb.finish() {
            if self.paper == Paper::Dots {
                b.fill_path(&path, &paint(line), FillRule::Winding, Transform::identity(), None);
            } else {
                let mut p = paint(line);
                p.anti_alias = false;
                b.stroke_path(
                    &path,
                    &p,
                    &Stroke { width: 1.0, ..Stroke::default() },
                    Transform::identity(),
                    None,
                );
            }
        }
        self.documents(&mut b, m);
        Some(b)
    }

    /// The pages of documents that are on it.
    pub fn documents(&self, p: &mut Pixmap, m: Shift) {
        for (_, item, by) in self.things(None).iter().filter(|t| t.1.locked()) {
            item.render(p, by.then(m));
        }
    }
}

/// The longest side of a picture in the list.
const THUMB: u32 = 320;

/// Between the lines of a board, in screen pixels; the phone draws the same ones.
pub const PAPER_STEP: f32 = 45.0;

/// [src] stretched to w x h.
pub fn scaled(src: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    if (src.width(), src.height()) == (w, h) {
        return Some(src.clone());
    }
    let mut out = Pixmap::new(w.max(1), h.max(1))?;
    let t = Transform::from_scale(w as f32 / src.width() as f32, h as f32 / src.height() as f32);
    let how = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    out.draw_pixmap(0, 0, src.as_ref(), &how, t, None);
    Some(out)
}

/// A drawing as it is kept: `boards/<id>.json` in the config folder, beside it `<id>.info.json`,
/// what the list shows, and its pictures as `<id>-<name>.png`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// The screen it was drawn on.
    pub w: u32,
    pub h: u32,
    pub pages: Vec<Page>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// When it was last changed, in milliseconds since 1970.
    pub changed: u64,
    pub pages: usize,
    /// The first page, small, as base64 PNG.
    #[serde(default)]
    pub thumb: String,
}

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn load(config: &Path) {
    let _ = DIR.set(config.join("boards"));
}

pub fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// The id comes from the phone and becomes a file name.
fn file(dir: &Path, id: &str, end: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.len() > 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("no such drawing".into());
    }
    Ok(dir.join(format!("{id}{end}")))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // A page can hold a picture of the screen.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, bytes))
        .and_then(|()| std::fs::rename(&tmp, path));
    written.map_err(|e| format!("cannot keep the drawing: {e}"))
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Drawing {
    fn pictures(&mut self) -> impl Iterator<Item = &mut Arc<Picture>> {
        self.pages.iter_mut().flat_map(|p| {
            let on = p.items.iter_mut().filter_map(|i| match i {
                Item::Image { pix, .. } => Some(pix),
                _ => None,
            });
            on.chain(p.shot.iter_mut())
        })
    }

    pub fn save(&mut self, dir: &Path) -> Result<(), String> {
        use base64::Engine;
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot keep the drawing: {e}"))?;
        let id = self.id.clone();
        for p in self.pictures() {
            let path = file(dir, &id, &format!("-{}.png", p.name))?;
            if !p.png.is_empty() && !path.exists() {
                write(&path, &p.png)?;
            }
        }
        write(&file(dir, &self.id, ".json")?, &serde_json::to_vec(self).map_err(|e| e.to_string())?)?;
        let first = self.pages.iter().find(|p| !p.is_empty()).or(self.pages.first());
        let thumb = first.and_then(|p| p.thumb(self.w, self.h)?.encode_png().ok());
        let info = Info {
            id: self.id.clone(),
            name: self.name.clone(),
            changed: now(),
            pages: self.pages.len(),
            thumb: base64::engine::general_purpose::STANDARD.encode(thumb.unwrap_or_default()),
        };
        write(&file(dir, &self.id, ".info.json")?, &serde_json::to_vec(&info).map_err(|e| e.to_string())?)
    }

    /// Opens one, fitted to a screen of w x h.
    pub fn open(dir: &Path, id: &str, w: u32, h: u32) -> Result<Drawing, String> {
        let bytes =
            std::fs::read(file(dir, id, ".json")?).map_err(|e| format!("cannot open the drawing: {e}"))?;
        let mut d: Drawing =
            serde_json::from_slice(&bytes).map_err(|e| format!("cannot open the drawing: {e}"))?;
        if d.pages.is_empty() {
            d.pages.push(Page::default());
        }
        for p in d.pictures() {
            // A file that is gone leaves an empty place, not a drawing that won't open.
            if p.name.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(png) = std::fs::read(dir.join(format!("{id}-{}.png", p.name)))
            {
                *p = Arc::new(Picture { name: p.name.clone(), w: p.w, h: p.h, png, pix: Mutex::default() });
            }
        }
        if (d.w, d.h) != (w, h) {
            let s = (w as f32 / d.w.max(1) as f32).min(h as f32 / d.h.max(1) as f32);
            let m = Shift { s, x: (w as f32 - d.w as f32 * s) / 2.0, y: (h as f32 - d.h as f32 * s) / 2.0 };
            for page in &mut d.pages {
                for item in &mut page.items {
                    *item = match &*item {
                        Item::Move(which, by) => Item::Move(which.clone(), by.seen_through(m)),
                        other => other.moved(m),
                    };
                }
                page.camera = page.camera.seen_through(m);
            }
            (d.w, d.h) = (w, h);
        }
        Ok(d)
    }
}

/// Every kept drawing, the last changed first.
pub fn list(dir: &Path) -> Vec<Info> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<Info> = files
        .filter(|p| p.to_string_lossy().ends_with(".info.json"))
        .filter_map(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok())
        .collect();
    all.sort_by_key(|i| std::cmp::Reverse(i.changed));
    all
}

pub fn delete(dir: &Path, id: &str) -> Result<(), String> {
    let gone = |p: &Path| std::fs::remove_file(p).map_err(|e| format!("cannot delete the drawing: {e}"));
    gone(&file(dir, id, ".json")?)?;
    gone(&file(dir, id, ".info.json")?)?;
    let pictures = std::fs::read_dir(dir).into_iter().flatten().flatten();
    pictures
        .filter(|f| f.file_name().to_string_lossy().starts_with(&format!("{id}-")))
        .try_for_each(|f| gone(&f.path()))
}

/// Names a kept drawing; one that is open is saved with it by its scene.
pub fn rename(dir: &Path, id: &str, name: &str) -> Result<(), String> {
    for end in [".json", ".info.json"] {
        let path = file(dir, id, end)?;
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot rename the drawing: {e}"))?;
        let mut v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        v["name"] = name.into();
        write(&path, v.to_string().as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(y: f32) -> Item {
        Item::Stroke {
            color: [255, 0, 0],
            opacity: 1.0,
            erase: false,
            points: vec![(10.0, y, 4.0), (50.0, y, 4.0), (90.0, y, 4.0)],
        }
    }

    fn alpha(p: &Pixmap, x: u32, y: u32) -> u8 {
        p.pixel(x, y).unwrap().alpha()
    }

    #[test]
    fn whole_strokes_go_move_and_copy() {
        let mut page = Page::default();
        page.push(line(20.0));
        page.push(line(60.0));
        assert_eq!(page.at((50.0, 24.0), 5.0, None), [0]);
        assert!(page.at((50.0, 40.0), 5.0, None).is_empty());
        let around = [(0.0, 10.0), (100.0, 10.0), (100.0, 30.0), (0.0, 30.0)];
        assert_eq!(page.within(&around), [0]);
        page.push(Item::Move(vec![0], Shift { s: 1.0, x: 0.0, y: 60.0 }));
        let ink = page.ink(100, 100, Shift::NONE, None).unwrap();
        assert_eq!((alpha(&ink, 50, 20), alpha(&ink, 50, 60), alpha(&ink, 50, 80)), (0, 255, 255));
        let copies = page.duplicate(&[0], Shift { s: 1.0, x: 0.0, y: 10.0 });
        assert_eq!(copies, [3]);
        page.push(Item::Hide(vec![0, 1]));
        let ink = page.ink(100, 100, Shift::NONE, None).unwrap();
        assert_eq!((alpha(&ink, 50, 60), alpha(&ink, 50, 80), alpha(&ink, 50, 90)), (0, 0, 255));
        // Cleared things stay gone, whatever was done to them.
        page.push(Item::Clear);
        page.push(line(40.0));
        assert_eq!(page.things(None).iter().map(|t| t.0).collect::<Vec<_>>(), [6]);
    }

    #[test]
    fn a_highlighter_is_even_where_it_crosses_itself() {
        let item = Item::Stroke {
            color: [255, 255, 0],
            opacity: 0.4,
            erase: false,
            points: vec![(10.0, 50.0, 12.0), (90.0, 50.0, 12.0), (50.0, 10.0, 12.0), (50.0, 90.0, 12.0)],
        };
        let mut p = Pixmap::new(100, 100).unwrap();
        item.render(&mut p, Shift::NONE);
        let all: std::collections::BTreeSet<u8> = p.pixels().iter().map(|c| c.alpha()).collect();
        assert!((100..=104).contains(all.last().unwrap()), "{all:?}");
    }

    #[test]
    fn shapes_are_hit_on_their_line_or_inside_when_filled() {
        for shape in [Shape::Rect, Shape::Circle, Shape::Triangle, Shape::Diamond, Shape::Star] {
            let mut page = Page::default();
            let item = |fill| Item::Shape {
                shape,
                color: [0; 3],
                opacity: 1.0,
                fill,
                width: 2.0,
                from: (10.0, 10.0),
                to: (90.0, 90.0),
            };
            page.push(item(false));
            assert!(page.at((50.0, 50.0), 3.0, None).is_empty(), "{shape:?} is hollow");
            page.push(item(true));
            assert_eq!(page.at((50.0, 50.0), 3.0, None), [1], "{shape:?} is filled");
            assert!(alpha(&page.ink(100, 100, Shift::NONE, None).unwrap(), 50, 50) == 255, "{shape:?}");
        }
    }

    #[test]
    fn a_document_stays_under_the_ink() {
        let mut red = Pixmap::new(10, 10).unwrap();
        red.fill(Color::from_rgba8(255, 0, 0, 255));
        let pix = Picture::new(red.encode_png().unwrap()).unwrap();
        let mut page = Page { background: Background::White, ..Page::default() };
        page.push(Item::Image { x: 0.0, y: 0.0, w: 100.0, pix, locked: true });
        page.push(Item::Clear);
        assert!(page.at((50.0, 50.0), 5.0, None).is_empty());
        assert_eq!(alpha(&page.ink(100, 100, Shift::NONE, None).unwrap(), 50, 50), 0);
        let (red, white) = (
            page.base(200, 200, Shift::NONE).unwrap(),
            page.base(200, 200, Shift { s: 1.0, x: 90.0, y: 0.0 }).unwrap(),
        );
        assert_eq!((red.pixel(50, 50).unwrap().green(), white.pixel(50, 50).unwrap().green()), (0, 255));
        // What is outside the screen is in the picture too.
        assert!(page.picture(50, 50, 1000).unwrap().width() > 100);
    }

    #[test]
    fn drawings_come_back_and_fit_another_screen() {
        let dir = std::env::temp_dir().join(format!("klink-boards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut page = Page { background: Background::White, paper: Paper::Dots, ..Page::default() };
        page.push(line(20.0));
        page.push(Item::Image {
            x: 10.0,
            y: 30.0,
            w: 20.0,
            pix: Picture::new(Pixmap::new(4, 4).unwrap().encode_png().unwrap()).unwrap(),
            locked: false,
        });
        page.push(Item::Move(vec![0], Shift { s: 1.0, x: 0.0, y: 30.0 }));
        let mut d = Drawing { id: "17".into(), name: String::new(), w: 100, h: 100, pages: vec![page] };
        d.save(&dir).unwrap();
        let back = Drawing::open(&dir, "17", 100, 100).unwrap();
        assert_eq!(back, d);
        assert!(
            matches!(&back.pages[0].items[1], Item::Image { pix, .. } if pix.pixels().is_some()),
            "its picture too"
        );
        let wide = Drawing::open(&dir, "17", 400, 200).unwrap();
        // Twice as big and centred: y 50 is now 100.
        let ink = wide.pages[0].ink(400, 200, Shift::NONE, None).unwrap();
        assert_eq!((alpha(&ink, 200, 100), alpha(&ink, 200, 40), alpha(&ink, 110, 100)), (255, 0, 0));
        rename(&dir, "17", "Map \"1\"").unwrap();
        let all = list(&dir);
        assert_eq!(
            (all.len(), all[0].name.as_str(), all[0].pages, all[0].thumb.is_empty()),
            (1, "Map \"1\"", 1, false)
        );
        assert!(Drawing::open(&dir, "../17", 1, 1).is_err() && delete(&dir, "").is_err());
        delete(&dir, "17").unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
