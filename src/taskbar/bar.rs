//! One dock window (one per monitor): a glass dock in the middle of its
//! side, drawn from a `BarScene`, and hit-tested for clicks. As a notch it
//! hangs flush from the edge with curved shoulders at both ends (the window
//! includes them; the buttons sit in the body between); as an island it is
//! a rounded pill floating off the edge.
//!
//! The dock is only as long as its contents. When that length changes it
//! springs to the new one the way the island does: growing moves the window
//! first and grows the glass from where it was; shrinking shrinks the glass
//! inside the window, which follows once the animation ends
//! (`finish_shrink`).

use std::sync::Once;

use std::f32::consts::FRAC_PI_2;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowLongW, HWND_TOPMOST, SET_WINDOW_POS_FLAGS, SWP_NOZORDER, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    RegisterClassExW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::badges::Badge;
use super::geometry::{self, Side};
use super::hide::{self, Hiding, Place};
use super::drop;
#[cfg(test)]
use super::layout::{BUTTON_W, layout_dock};
use super::layout::{Contents, DOCK_PAD, DockParts, TRAY_W, layout_scaled, stretch};
use super::lens::{MAX_GROWTH, Lens};
use crate::config::{BarShape, Rgba, StartLogo, TaskbarCfg, Theme, StatusItem, resolved_status_order};
use crate::controls::panel::{battery_color, battery_glyph};
use crate::layout::{RectF, RectI};
use crate::log;
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn};
use crate::monitors::MonitorInfo;
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::render::shoulder::Edge;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

pub const CLASS: PCWSTR = w!("PixelPerchBar");

/// The dock's corner radius (DIP).
const DOCK_RADIUS: f32 = 14.0;
/// A notch dock's curved shoulders where it meets the screen edge (DIP).
const SHOULDER: f32 = 10.0;

/// How much of a tucked dock's window stays on the screen's edge (px).
const STRIP_PX: i32 = 2;

/// `dip` moved to the nearest whole number of pixels at `scale`: two glass
/// pieces that meet there share no half-covered row (a dark seam).
fn whole_px_dip(dip: f32, scale: f32) -> f32 {
    (dip * scale).round() / scale
}
/// The magnifier on the search button (DIP).
const SEARCH_ICON: f32 = 19.0;
/// The Windows logo on the Start button (DIP).
const LOGO: f32 = 16.0;
const LOGO_GAP: f32 = 1.5;
/// The square behind an icon (DIP): its size, the least room left on each
/// side across the dock, and the least gap to the next one.
const HIGHLIGHT: f32 = 28.0;
const HIGHLIGHT_EDGE: f32 = 4.0;
const HIGHLIGHT_APART: f32 = 4.0;
const ZOOM_APART: f32 = 3.0;
/// The battery's and clock's highlight: this far inside their cell (DIP).
const WIDE_INSET: f32 = 3.0;
const HOVER_ALPHA: u8 = 0x1A;
/// The glass's lit rim, on the side facing the middle of the screen.
const RIM: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0x1A);
const LINE_H: f32 = 16.0;
const TEXT_SIZE: f32 = 12.0;
/// The network's speed, always showing: two short lines.
const SPEED_TEXT: f32 = 11.0;
/// The widest the speed gets, "↓ 99.9M", at SPEED_TEXT.
const SPEED_TEXT_MAX: f32 = 40.0;
/// Between the network icon and its speed.
const SPEED_GAP: f32 = 5.0;
const BATTERY_ICON: f32 = 16.0;
/// Between the battery's icon and its percentage.
const BATTERY_GAP: f32 = 3.0;
/// App icons (DIP).
pub const ICON: f32 = 20.0;
/// Space between a larger icon and the edge of its highlight, together.
const ICON_ROOM: f32 = 6.0;
/// Total padding along the dock at full zoom.
const WAVE_GAP: f32 = 2.0;
/// A tray icon (Windows' small icon size) and the "^" arrow.
pub const TRAY_ICON: f32 = 16.0;
const CHEVRON: f32 = 12.0;
/// The running pill (DIP): thickness, and its length for a running app and
/// for the one in front.
const PILL_THICK: f32 = 3.0;
const PILL_RUNNING: f32 = 6.0;
const PILL_ACTIVE: f32 = 16.0;
/// Behind the app in front, and behind one asking for attention.
const ACTIVE_ALPHA: u8 = 0x1E;
const FLASH_ALPHA: u8 = 0x60;
/// How far an unread count may extend beyond the icon (DIP).
const BADGE_OVER: f32 = 7.0;
const BADGE_COLOR: Rgba = Rgba(0xE5, 0x39, 0x4B, 0xFF);
/// An icon grown less than this is drawn as it is.
const ZOOM_MIN: f32 = 1.02;
/// Segoe Fluent Icons: "more" and a plain app, for one without an icon.
const GLYPH_MIC: char = '\u{E720}';
const GLYPH_MIC_OFF: char = '\u{EC54}';
const MIC_ICON: f32 = 15.0;
const GLYPH_WIFI: char = '\u{E701}';
const GLYPH_WIFI_1: char = '\u{E871}';
const GLYPH_WIFI_2: char = '\u{E872}';
const GLYPH_WIFI_3: char = '\u{E873}';
const GLYPH_WIRED: char = '\u{E839}';
/// The speaker with no, one, two and three waves.
const GLYPH_SOUND: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
const GLYPH_SOUND_MUTED: char = '\u{E74F}';
/// Quick settings: sliders.
const GLYPH_QUICK: char = '\u{E9E9}';
const MUTED: Rgba = Rgba(0xFF, 0x6B, 0x6B, 0xFF);
const GLYPH_MORE: char = '\u{E712}';
const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_APP: char = '\u{ECAA}';

/// What a point on the dock is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarHit {
    Start,
    Search,
    Task(usize),
    More,
    Tray(usize),
    Chevron,
    Mic,
    /// The keyboard language.
    Lang,
    /// The network; a click shows its speed.
    Net,
    /// The speaker; a click opens the volume, the wheel turns it.
    Sound,
    /// Quick settings, on a PC without a battery.
    Quick,
    Battery,
    Clock,
    /// The strip that shows the desktop.
    Desktop,
}

/// The microphone, as its button shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mic {
    pub muted: bool,
    /// An app is listening.
    pub in_use: bool,
}

/// The network, as its button shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Net {
    /// Wi-Fi, with its signal bars (0..=4) when Windows knows them.
    Wifi(Option<u8>),
    Wired,
    Offline,
}

/// The speaker, as its button shows it: only what its glyph can tell
/// apart, so the dock redraws when that changes and not on every step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sound {
    pub muted: bool,
    /// 0 (silent) to 3.
    pub waves: u8,
}

impl Sound {
    pub fn of(level: f32, muted: bool) -> Sound {
        let waves = match level {
            l if l < 0.01 => 0,
            l if l < 0.34 => 1,
            l if l < 0.67 => 2,
            _ => 3,
        };
        Sound { muted, waves }
    }

    fn glyph(self) -> char {
        if self.muted { GLYPH_SOUND_MUTED } else { GLYPH_SOUND[usize::from(self.waves.min(3))] }
    }
}

/// Everything a dock shows, built by the host for each draw.
pub struct BarScene {
    /// (time, date), when the dock has a clock.
    pub clock: Option<(String, String)>,
    pub accent: Rgba,
    pub hover: Option<BarHit>,
    /// With the button for Windows' search.
    pub search: bool,
    /// `None` on a PC without one, or when its button is off.
    pub mic: Option<Mic>,
    /// The keyboard language, with more than one to switch between.
    pub lang: Option<super::lang::LangLabel>,
    /// The Start button's colours.
    pub start_logo: StartLogo,
    /// With the Start button (#40).
    pub start: bool,
    /// (percent, charging); `None` on a PC without a battery.
    pub battery: Option<(u8, bool)>,
    /// `None` when its button is off.
    pub net: Option<Net>,
    /// The speed each way (bytes a second), when it always shows.
    pub net_rates: Option<(f64, f64)>,
    /// `None` without a speaker, or when its button is off.
    pub sound: Option<Sound>,
    /// The quick settings button, in the battery's place on a PC.
    pub quick: bool,
    /// Every app, pinned ones first. Those that don't fit go under "more".
    pub tasks: Vec<TaskCell>,
    /// The tray icons kept on the dock (a missing picture leaves a gap).
    pub tray: Vec<Option<ID2D1Bitmap1>>,
    /// The "^" button when icons are kept off the dock: whether its
    /// flyout is open.
    pub chevron: Option<bool>,
    /// With the "Show desktop" strip at the end.
    pub desktop: bool,
    /// Its short line; without it the strip shows only under the pointer.
    pub desktop_line: bool,
}

impl BarScene {
    /// The clock is independent of the system tray. Remove controls before
    /// layout so they leave neither empty slots nor invisible click targets.
    pub(super) fn with_tray(mut self, show: bool) -> Self {
        if !show {
            self.tray.clear();
            self.chevron = None;
            self.mic = None;
            self.lang = None;
            self.battery = None;
            self.net = None;
            self.net_rates = None;
            self.sound = None;
            self.quick = false;
            self.desktop = false;
            self.desktop_line = false;
        }
        self
    }
}

/// One app's button.
pub struct TaskCell {
    pub icon: Option<ID2D1Bitmap1>,
    /// A larger one, for when it grows under the pointer.
    pub large: Option<ID2D1Bitmap1>,
    /// Unread notifications, as its badge says it.
    pub badge: Option<Badge>,
    pub running: bool,
    /// One of its windows is in front.
    pub active: bool,
    /// One of its windows asks for attention.
    pub flashing: bool,
}

/// Whether a dock is to come above other topmost windows: its strip always,
/// the whole dock only after it has moved.
fn comes_forward(place: Place, moved: bool) -> bool {
    match place {
        Place::Tucked => true,
        Place::Out => moved,
        Place::Gone => false,
    }
}

pub struct Bar {
    pub hwnd: HWND,
    pub monitor: MonitorInfo,
    pub visual: IslandVisual,
    /// Every part, in window DIPs.
    pub parts: DockParts,
    pub hits: Vec<(RectF, BarHit)>,
    /// The icons' growth under the pointer.
    pub lens: Lens,
    pub(super) lens_pending: bool,
    extensions: Vec<RectI>,
    /// What was last drawn, to draw again as the icons grow.
    scene: Option<BarScene>,
    /// The part the highlight is on, to keep it there as the parts move.
    hovered: Option<BarHit>,
    /// Stays with the lens until the last frame of its return.
    zoom_hit: Option<BarHit>,
    /// Its window has moved since it last came in front (see `raise`).
    moved: bool,
    /// The strip the dock has along its edge (physical px).
    pub area: RectI,
    /// The strip Windows holds for this dock as an app bar, if any.
    pub appbar: Option<RectI>,
    /// Where the window is (physical px); longer than `dock` while it shrinks.
    pub rect: RectI,
    /// Where the window was when its parts were laid out: `hits` count from
    /// there, also while the dock is tucked and the window only a strip.
    laid: RectI,
    /// Where the dock is (physical px); `None` until the first draw.
    dock: Option<RectI>,
    /// The same while it isn't swollen under the pointer.
    rest: Option<RectI>,
    /// A shrink is animating; the window follows when it ends.
    shrinking: bool,
    /// Where the window takes the pointer, when not all of it (see `clip`).
    clipped: Option<RectI>,
    /// Whether it makes way for windows (see `hide`).
    pub hiding: Hiding,
    /// Sliding into its edge; the window becomes a strip when it ends.
    tucking: bool,
    /// Match completions to the current slide, even after rapid reversals.
    slide_id: usize,
    /// The pointer is pushing against its edge; `TIMER_EDGE` runs.
    pub edge_touched: bool,
    pub side: Side,
    /// Thickness and gap from the screen edge (DIP).
    thick: f32,
    /// Resting icon scale on this screen.
    icons: f32,
    pub(super) hover_radius: f32,
    pub(super) zoom_enabled: bool,
    gap: f32,
    /// The edge a notch dock hangs from; `None` for an island.
    hang: Option<Edge>,
    /// Along the screen's whole edge rather than fitted to its contents.
    pub full: bool,
    status_order: [StatusItem; 8],
    status_size: f32,
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

fn create_window(r: RectI) -> Result<HWND> {
    register_class();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("PixelPerch taskbar"),
            WS_POPUP,
            r.left,
            r.top,
            r.width(),
            r.height(),
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // Opt in to the compositor's blurred host backdrop (the glass).
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&on as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
        Ok(hwnd)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if let Some(r) = super::route(hwnd, msg, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn size_of_rect(r: RectI) -> Vector2 {
    Vector2 { x: r.width() as f32, y: r.height() as f32 }
}

/// Where `inner` starts inside `outer` (physical px).
fn offset_in(inner: RectI, outer: RectI) -> Vector2 {
    Vector2 { x: (inner.left - outer.left) as f32, y: (inner.top - outer.top) as f32 }
}

fn contains(outer: RectI, inner: RectI) -> bool {
    inner.left >= outer.left && inner.top >= outer.top && inner.right <= outer.right && inner.bottom <= outer.bottom
}

const ZERO: Vector2 = Vector2 { x: 0.0, y: 0.0 };

/// Fixed padding around the configured dock height, independent of zoom.
fn rest_swell() -> f32 {
    10.0
}

/// Leave the screen-facing edge fixed while the icons rise.
fn lift(icons: f32) -> f32 {
    (ICON * icons + 16.0).ceil()
}

/// Reserve the same transparent space before the dock appears as when it
/// is magnified. Moving the HWND on mouse entry can precede the compositor
/// update by a frame, shifting the entire dock toward the desktop.
fn dock_window(mut dock: RectI, side: Side, icons: f32, scale: f32) -> RectI {
    let extra = (lift(icons) * MAX_GROWTH * scale).ceil() as i32;
    match side {
        Side::Bottom => dock.top -= extra,
        Side::Top => dock.bottom += extra,
        Side::Right => dock.left -= extra,
        Side::Left => dock.right += extra,
    }
    dock
}

fn matches_completion(tucking: bool, current: usize, completed: usize) -> bool {
    if tucking { completed != 0 && completed == current } else { completed == 0 }
}

/// Whether the dock, gone down to `dock`, stays in its `window`: moving a
/// window and the glass's new place inside it reach the screen a frame
/// apart, and the dock jumped.
fn settles_in(window: RectI, dock: RectI, place: Place) -> bool {
    place == Place::Out && contains(window, dock)
}

/// The gap to the screen's edge and the corners' radius (DIP). Full width,
/// the dock lies flat on the edge with square corners, like Windows' own
/// taskbar (#37).
fn flat(full: bool, gap: f32) -> (f32, f32) {
    if full { (0.0, 0.0) } else { (gap, DOCK_RADIUS) }
}

/// `dock` in the window's own coordinates, for the window's region: the
/// pointer beside the dock goes to what is under it.
fn region_in(dock: RectI, window: RectI) -> RectI {
    RectI { left: dock.left - window.left, top: dock.top - window.top, right: dock.right - window.left, bottom: dock.bottom - window.top }
}

impl Bar {
    /// A dock on `side` of `mon`. It shows on its first draw.
    pub fn new(dev: &RenderDevice, mon: &MonitorInfo, cfg: &TaskbarCfg, side: Side) -> Result<Bar> {
        let (thick, gap) = (dock_thickness(cfg.height_dip(), cfg.icon_scale()), cfg.gap_dip());
        let notch = cfg.shape == BarShape::Notch;
        let hang = notch.then(|| edge_of(side));
        let full = cfg.width == crate::config::BarWidth::Full;
        let (edge, _) = flat(full, gap);
        let area = geometry::reserve_rect(mon.rect, mon.scale, thick + rest_swell(), edge, side);
        let first = geometry::dock_rect(area, mon.scale, thick, edge, thick, side);
        let hwnd = create_window(first)?;
        let visual = match IslandVisual::dock(dev, hwnd) {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(e);
            }
        };
        let mut visual = visual;
        visual.set_pace(cfg.speed.pace());
        // From here, Drop destroys the window.
        let mut bar = Bar {
            hwnd,
            monitor: mon.clone(),
            visual,
            parts: DockParts::default(),
            hits: Vec::new(),
            hovered: None,
            zoom_hit: None,
            lens: Lens { gap: cfg.app_spacing_dip(), ..Lens::default() },
            lens_pending: false,
            extensions: Vec::new(),
            moved: false,
            scene: None,
            area,
            appbar: None,
            rect: first,
            laid: first,
            dock: None,
            rest: None,
            shrinking: false,
            clipped: None,
            hiding: Hiding::default(),
            tucking: false,
            slide_id: 0,
            edge_touched: false,
            side,
            thick,
            icons: cfg.icon_scale(),
            hover_radius: cfg.hover_radius_dip(),
            zoom_enabled: cfg.zoom,
            gap,
            hang,
            full,
            status_order: resolved_status_order(&cfg.status_order),
            status_size: cfg.status_percent() / 100.0,
        };
        bar.place(dev)?;
        drop::accept(hwnd);
        Ok(bar)
    }

    /// Takes the dock's strip on its monitor's edge (again after a monitor
    /// change) and puts a drawn dock back in the middle of it.
    pub fn place(&mut self, dev: &RenderDevice) -> Result<()> {
        let s = self.monitor.scale;
        self.area = geometry::reserve_rect(self.monitor.rect, s, self.thick + rest_swell(), self.edge_gap(), self.side);
        // One surface big enough for any size the dock can take.
        let more = (lift(self.icons) * MAX_GROWTH * s).ceil();
        let (mw, mh) = if self.side.is_vertical() { (more, 0.0) } else { (0.0, more) };
        self.visual.resize_content(dev, self.area.width() as f32 + mw, self.area.height() as f32 + mh)?;
        if self.dock.is_some() {
            self.lens = Lens { gap: self.lens.gap, ..Lens::default() };
            let dock = self.dock_for(self.parts.len, rest_swell());
            self.rest = Some(dock);
            self.jump_to(dock)?;
        }
        Ok(())
    }

    /// Where a dock with contents `len` long goes, swollen by `swell` (DIP).
    fn dock_for(&self, len: f32, swell: f32) -> RectI {
        geometry::dock_rect(self.area, self.monitor.scale, self.thick + swell, self.edge_gap(), self.dock_len(len), self.side)
    }

    /// Between the dock and the screen's edge (DIP): none while full width.
    fn edge_gap(&self) -> f32 {
        flat(self.full, self.gap).0
    }

    fn radius_dip(&self) -> f32 {
        flat(self.full, self.gap).1
    }

    fn radius_px(&self) -> f32 {
        self.radius_dip() * self.monitor.scale
    }

    /// The notch's shoulder width at each end (DIP); 0 for an island, and
    /// for a dock lying flat across the whole edge.
    fn shoulder(&self) -> f32 {
        if self.hang.is_some() && !self.full { whole_px_dip(SHOULDER, self.monitor.scale) } else { 0.0 }
    }

    fn shoulder_px(&self) -> f32 {
        (self.shoulder() * self.monitor.scale).round()
    }

    /// The dock's length (DIP) for contents `len` long: plus the shoulders.
    fn dock_len(&self, len: f32) -> f32 {
        len + 2.0 * self.shoulder()
    }

    /// Where the body (the buttons' strip) starts inside the dock (DIP).
    fn body_start(&self) -> (f32, f32) {
        if self.side.is_vertical() { (0.0, self.shoulder()) } else { (self.shoulder(), 0.0) }
    }

    fn window_for(&self, dock: RectI) -> RectI {
        if self.hiding.place() == Place::Out {
            dock_window(dock, self.side, self.icons, self.monitor.scale)
        } else {
            dock
        }
    }

    pub(super) fn pointer_over(&self) -> bool {
        self.pointer_on_dock(false)
    }

    /// Use one cursor sample for the buttons and gap. The pointer can
    /// cross their boundary between two calls to GetCursorPos.
    pub(super) fn pointer_on_dock(&self, include_gap: bool) -> bool {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() { return false; }
        let Some(dock) = self.dock else { return false };
        dock.contains(pt.x, pt.y)
            || (include_gap && hide::keep_open_strip(dock, self.monitor.rect, STRIP_PX, self.side).contains(pt.x, pt.y))
            || self.extensions.iter().any(|r| r.contains(pt.x - self.rect.left, pt.y - self.rect.top))
    }

    /// Moves the window to the dock's place `r`: a strip along the screen's
    /// edge while the dock is tucked away, and unseen while it is gone.
    fn set_window(&mut self, r: RectI) -> Result<()> {
        let place = self.hiding.place();
        let r = if place == Place::Tucked { hide::strip_rect(r, self.monitor.rect, STRIP_PX, self.side) } else { r };
        self.rect = r;
        let show = if place == Place::Gone { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW };
        // It keeps its place among the topmost windows: Windows may just be
        // bringing the windows back (Win+D), and one it puts behind a dock
        // that has come in front of another topmost window would stay on top
        // of everything (#194). `raise` follows once they have settled.
        let order = if self.is_topmost() { SWP_NOZORDER } else { SET_WINDOW_POS_FLAGS(0) };
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE | show | order)? };
        self.moved = true;
        self.clip(None);
        Ok(())
    }

    /// Lets the window take the pointer on `dock` only (or on all of it).
    fn clip(&mut self, dock: Option<RectI>) {
        if self.clipped == dock && self.extensions.is_empty() {
            return;
        }
        self.extensions.clear();
        self.clipped = dock;
        unsafe {
            // The window owns the region from here on.
            let region = dock.map(|d| region_in(d, self.rect)).map(|r| CreateRectRgn(r.left, r.top, r.right, r.bottom));
            if SetWindowRgn(self.hwnd, region, true) == 0 {
                log::debug("taskbar region failed");
            }
        }
    }

    /// Puts the glass on `dock` at once, the window staying where it is when
    /// it has room (see `settles_in`).
    fn settle(&mut self, dock: RectI) -> Result<()> {
        if !settles_in(self.rect, dock, self.hiding.place()) {
            return self.jump_to(dock);
        }
        self.dock = Some(dock);
        self.shrinking = false;
        let (r, sh) = (self.radius_px(), self.shoulder_px());
        self.visual.set_shape(size_of_rect(dock), offset_in(dock, self.rect), r, self.hang, sh, false)?;
        self.clip(Some(dock));
        Ok(())
    }

    fn is_topmost(&self) -> bool {
        unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
    }

    /// Above other topmost windows again: a dock that has moved, and a tucked
    /// one's strip, as a window over it would take the pointer that calls the
    /// dock. Only once the windows have settled (see `set_window`).
    pub fn raise(&mut self) {
        let moved = std::mem::take(&mut self.moved);
        // Never over a game that holds the screen: it would minimise (#37).
        if comes_forward(self.hiding.place(), moved) && !crate::monitors::game_holds_screen() {
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// Back above our tray window, which has just come in front: while the
    /// desktop shows, Windows remembers the order the windows had (#194).
    pub fn raise_again(&mut self) {
        self.moved = true;
        self.raise();
    }

    /// Where the dock is when out and the pointer elsewhere (physical px);
    /// `None` until drawn.
    pub fn dock(&self) -> Option<RectI> {
        self.rest
    }

    /// Where the pointer calls a tucked dock.
    pub fn strip(&self) -> RectI {
        hide::strip_rect(self.dock.unwrap_or(self.rect), self.monitor.rect, STRIP_PX, self.side)
    }

    /// From its place to just past its edge (px).
    fn way_out(&self) -> Vector2 {
        let t = ((self.thick + rest_swell() + self.edge_gap()) * self.monitor.scale).ceil();
        match self.side {
            Side::Left => Vector2 { x: -t, y: 0.0 },
            Side::Right => Vector2 { x: t, y: 0.0 },
            Side::Top => Vector2 { x: 0.0, y: -t },
            Side::Bottom => Vector2 { x: 0.0, y: t },
        }
    }

    /// Back to its full window, the dock itself still past the edge. Draw
    /// it, then `slide_in`.
    pub fn open_up(&mut self) -> Result<()> {
        self.tucking = false;
        self.dock.map_or(Ok(()), |d| self.jump_to(d))
    }

    pub fn slide_in(&self, ms: u32) -> Result<()> {
        self.visual.slide(ZERO, 1.0, ms, 0)
    }

    /// Off to where `hiding` says, coming from `was`.
    pub fn put_away(&mut self, was: Place, ms: u32) -> Result<()> {
        self.lens = Lens { gap: self.lens.gap, ..Lens::default() };
        if let Some(rest) = self.rest.filter(|r| self.dock.is_some_and(|d| d != *r)) {
            self.jump_to(rest)?;
        }
        let slides = ms > 0 && was == Place::Out && self.hiding.place() == Place::Tucked;
        self.tucking = slides;
        self.slide_id = self.slide_id.wrapping_add(1).max(1);
        self.visual.slide(self.way_out(), 0.0, if slides { ms } else { 0 }, if slides { self.slide_id } else { 0 })?;
        match self.dock {
            Some(d) if !slides => self.set_window(d),
            _ => Ok(()),
        }
    }

    /// Puts the window and the glass on `dock` at once.
    fn jump_to(&mut self, dock: RectI) -> Result<()> {
        self.dock = Some(dock);
        self.shrinking = false;
        let window = self.window_for(dock);
        self.set_window(window)?;
        if window != dock { self.clip(Some(dock)); }
        let (r, sh) = (self.radius_px(), self.shoulder_px());
        self.visual.set_shape(size_of_rect(dock), offset_in(dock, window), r, self.hang, sh, false)
    }

    /// Springs the dock to `dock` (see the module notes).
    fn spring_to(&mut self, dock: RectI) -> Result<()> {
        let Some(old) = self.dock else { return self.jump_to(dock) };
        if old == dock {
            return Ok(());
        }
        self.dock = Some(dock);
        let (r, hang, sh) = (self.radius_px(), self.hang, self.shoulder_px());
        let window = self.window_for(dock);
        if contains(self.rect, window) {
            self.shrinking = true;
            // Growing back inside a window kept larger: all of it again.
            self.clip(Some(old.union(&dock)));
            return self.visual.set_shape(size_of_rect(dock), offset_in(dock, self.rect), r, hang, sh, true);
        }
        // Growing: the glass starts where it was, inside the new window.
        self.shrinking = false;
        self.visual.set_shape(size_of_rect(old), offset_in(old, window), r, hang, sh, false)?;
        self.set_window(window)?;
        if window != dock { self.clip(Some(dock)); }
        self.visual.set_shape(size_of_rect(dock), offset_in(dock, window), r, hang, sh, true)
    }

    /// After a shrink's animation: the window follows the dock. Returns
    /// whether it moved (and so needs a redraw).
    pub fn finish_shrink(&mut self, slide: usize) -> Result<bool> {
        if !matches_completion(self.tucking, self.slide_id, slide) { return Ok(false); }
        if std::mem::take(&mut self.tucking) {
            self.shrinking = false;
            return self.dock.map_or(Ok(false), |d| self.jump_to(d).map(|_| false));
        }
        if !std::mem::take(&mut self.shrinking) {
            return Ok(false);
        }
        let Some(dock) = self.dock else { return Ok(false) };
        self.settle(dock)?;
        Ok(true)
    }

    /// Only the speed changed: paints it again without laying the dock out
    /// or touching the hover highlight. The speed's width is fixed, so
    /// nothing moves; a full draw each second made the button flicker.
    pub fn set_net_rates(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme, rates: (f64, f64)) {
        let Some(scene) = &mut self.scene else { return };
        if scene.net_rates.is_none() { return; }
        scene.net_rates = Some(rates);
        self.repaint(dev, text, theme);
    }

    pub(super) fn status_scale(&self) -> f32 {
        status_scale(self.status_size, self.thick + rest_swell())
    }

    pub fn set_status(&mut self, cfg: &TaskbarCfg) {
        self.status_order = resolved_status_order(&cfg.status_order);
        self.status_size = cfg.status_percent() / 100.0;
    }

    pub fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme, scene: BarScene) {
        let hover = scene.hover;
        self.scene = Some(scene);
        self.lay_out();
        self.repaint(dev, text, theme);
        self.show_hover(hover, theme);
    }

    /// The next frame of the effect under the pointer.
    pub fn draw_lens(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        self.lay_out();
        self.repaint(dev, text, theme);
        // The icons moved as they grew: the highlight goes with its own,
        // never staying on the spot it was first put (a fast pointer).
        self.show_hover(self.hovered, theme);
    }

    /// Puts the dock and its parts where the scene and the lens want them.
    fn lay_out(&mut self) {
        let Some(scene) = &self.scene else { return };
        let s = self.monitor.scale;
        let vertical = self.side.is_vertical();
        let span = if vertical { self.area.height() } else { self.area.width() } as f32 / s - 2.0 * self.shoulder();
        let contents = Contents {
            no_start: !scene.start,
            tasks: scene.tasks.len(),
            tray: scene.tray.len(),
            chevron: scene.chevron.is_some(),
            search: scene.search,
            mic: scene.mic.is_some(),
            lang: scene.lang.is_some(),
            net: scene.net.is_some(),
            net_speed: scene.net_rates.is_some(),
            sound: scene.sound.is_some(),
            quick: scene.quick,
            battery: scene.battery.is_some(),
            clock: scene.clock.is_some(),
            desktop: scene.desktop,
            status_order: self.status_order,
        };
        let parts = layout_scaled(self.thick + rest_swell(), span, vertical, contents, button_width(self.icons, self.lens.gap), self.status_scale());
        let parts = if self.full { stretch(&parts, span, vertical) } else { parts };
        let dock = self.dock_for(parts.len, rest_swell());
        self.rest = Some(dock);
        if let Err(e) = self.spring_to(dock) {
            log::debug(&format!("taskbar resize failed: {e}"));
        }
        // Into window coordinates: the window can be larger than the dock.
        let at = offset_in(dock, self.rect);
        self.laid = self.rect;
        let (dx, dy) = self.body_start();
        self.parts = parts.moved(at.x / s + dx, at.y / s + dy);
        magnify(&mut self.parts, self.side, self.icons, self.lens);
        self.hits = hits_of(&self.parts);
        self.zoom_hit = wave_target(&self.hits, self.side, self.lens);
        if self.hiding.place() == Place::Out {
            let base = if self.shrinking { self.clipped.unwrap_or(dock) } else { dock };
            if self.lens.at_rest() {
                self.clip(Some(base));
            } else {
                self.clip_icons(base);
            }
        }
    }

    /// Keep the transparent space above the other buttons click-through.
    fn clip_icons(&mut self, dock: RectI) {
        let mut extra = Vec::new();
        for &(cell, hit) in &self.hits {
            if !matches!(hit, BarHit::Start | BarHit::Search | BarHit::Task(_)) { continue; }
            let zoom = icon_zoom(cell, self.side, self.icons, self.lens);
            if zoom <= self.icons { continue; }
            let task = match hit {
                BarHit::Task(i) => self.scene.as_ref().and_then(|s| s.tasks.get(i)),
                _ => None,
            };
            let badge = task.is_some_and(|t| t.badge.is_some());
            let highlight = (badge && self.zoom_hit == Some(hit)) || task.is_some_and(|t| t.flashing);
            let extension = icon_extension(cell, self.side, zoom, badge, highlight);
            let r = cell_on_screen(self.rect, extension, self.monitor.scale);
            if !contains(dock, r) { extra.push(region_in(r, self.rect)); }
        }
        if self.clipped == Some(dock) && self.extensions == extra { return; }
        let base = region_in(dock, self.rect);
        unsafe {
            let region = CreateRectRgn(base.left, base.top, base.right, base.bottom);
            if region.is_invalid() { return; }
            for r in &extra {
                let part = CreateRectRgn(r.left, r.top, r.right, r.bottom);
                if !part.is_invalid() {
                    let _ = CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
                    let _ = DeleteObject(part.into());
                }
            }
            if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
                log::debug("taskbar icon region failed");
                return;
            }
        }
        self.clipped = Some(dock);
        self.extensions = extra;
    }

    /// Paints the last scene again, where everything already is.
    pub fn repaint(&self, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let (Some(scene), Some(dock)) = (&self.scene, self.dock) else { return };
        let s = self.monitor.scale;
        let at = offset_in(dock, self.rect);
        let (dx, dy) = self.body_start();
        let body = RectF {
            x: at.x / s + dx,
            y: at.y / s + dy,
            w: dock.width() as f32 / s - 2.0 * dx,
            h: dock.height() as f32 / s - 2.0 * dy,
        };
        let look = Look { theme, side: self.side, lens: self.lens, hair: 1.0 / s, icons: self.icons, status: self.status_scale(), hovered: self.zoom_hit, hover_radius: self.hover_radius, zoom_enabled: self.zoom_enabled, radius: self.radius_dip() };
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, s, |p| paint(p, &self.parts, body, scene, &look));
        if let Err(e) = res {
            log::debug(&format!("taskbar draw failed: {e}"));
        }
    }

    /// Glides the glass highlight to the part under the pointer (or fades it).
    pub fn show_hover(&mut self, part: Option<BarHit>, theme: &Theme) {
        self.hovered = part;
        let s = self.monitor.scale;
        // Zooming buttons paint their own highlight above the glass clip.
        let part = part.filter(|hit| match hit {
            BarHit::Task(i) => !self.zoom_enabled && self.scene.as_ref().and_then(|s| s.tasks.get(*i)).is_some_and(|t| t.badge.is_some()),
            BarHit::Start | BarHit::Search => false,
            _ => true,
        });
        let cell = part.and_then(|hv| self.hits.iter().find(|(_, h)| *h == hv)).map(|(r, hit)| {
            let cell = *r;
            let r = match hit {
                BarHit::Tray(_) | BarHit::Chevron | BarHit::Mic | BarHit::Sound | BarHit::Quick
                | BarHit::Battery | BarHit::Clock | BarHit::Lang | BarHit::Net => tray_highlight(cell, self.side, self.status_scale()),
                BarHit::Desktop => wide_highlight(cell, self.side, self.thick - 2.0 * WIDE_INSET),
                BarHit::Start | BarHit::Search | BarHit::Task(_) => {
                    resting_highlight(cell, self.side, self.icons, icon_zoom(cell, self.side, self.icons, self.lens))
                }
                _ => highlight_rect(cell, self.side, 1.0),
            };
            RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s }
        });
        let c = Rgba(theme.text.0, theme.text.1, theme.text.2, HOVER_ALPHA);
        // The wave already animates the button. A second spring would lag
        // behind its indicator, especially when crossing several buttons.
        let radius = cell.map_or(0.0, |r| (self.hover_radius * s).min(r.w.min(r.h) / 2.0));
        let result = if self.lens.at_rest() {
            self.visual.set_highlight(cell, radius, c)
        } else {
            self.visual.set_highlight_now(cell, radius, c)
        };
        if let Err(e) = result {
            log::debug(&format!("taskbar hover failed: {e}"));
        }
    }

    /// What is under a client point (physical px).
    pub fn hit(&self, x_px: i32, y_px: i32) -> Option<BarHit> {
        let s = self.monitor.scale;
        hit_at(&self.hits, x_px as f32 / s, y_px as f32 / s)
    }

    /// Where a part is on screen (physical px).
    pub fn part_on_screen(&self, part: BarHit) -> Option<RectI> {
        let (r, _) = self.hits.iter().find(|(_, h)| *h == part)?;
        Some(cell_on_screen(self.laid, *r, self.monitor.scale))
    }

    /// How many apps have a button; the rest are under "more".
    pub fn shown_tasks(&self) -> usize {
        self.parts.tasks.len()
    }
}

/// The "^" arrow: pointing into the screen, back toward the dock while
/// its flyout is open.
pub fn chevron_glyph(side: Side, open: bool) -> char {
    const UP: char = '\u{E96D}';
    const DOWN: char = '\u{E96E}';
    const LEFT: char = '\u{E96F}';
    const RIGHT: char = '\u{E970}';
    let (into, back) = match side {
        Side::Bottom => (UP, DOWN),
        Side::Top => (DOWN, UP),
        Side::Left => (RIGHT, LEFT),
        Side::Right => (LEFT, RIGHT),
    };
    if open { back } else { into }
}

/// A `size` square in the middle of `cell`.
pub fn centred(cell: RectF, size: f32) -> RectF {
    RectF { x: cell.x + (cell.w - size) / 2.0, y: cell.y + (cell.h - size) / 2.0, w: size, h: size }
}

/// The notch edge for a dock on `side`.
fn edge_of(side: Side) -> Edge {
    match side {
        Side::Bottom => Edge::Bottom,
        Side::Top => Edge::Top,
        Side::Left => Edge::Left,
        Side::Right => Edge::Right,
    }
}

/// A cell (window DIPs) on screen (physical px), from the window's corner.
fn cell_on_screen(window: RectI, cell: RectF, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    RectI {
        left: window.left + px(cell.x),
        top: window.top + px(cell.y),
        right: window.left + px(cell.x + cell.w),
        bottom: window.top + px(cell.y + cell.h),
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        if self.appbar.take().is_some() {
            super::appbar::remove(self.hwnd);
        }
        drop::refuse(self.hwnd);
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The "Show desktop" strip with the dock's end after it: the pointer pushed
/// into the corner is on it (#108).
fn to_the_end(strip: RectF) -> RectF {
    if strip.w > strip.h { RectF { h: strip.h + DOCK_PAD, ..strip } } else { RectF { w: strip.w + DOCK_PAD, ..strip } }
}

/// Every clickable part, in DIPs.
pub(super) fn hits_of(p: &DockParts) -> Vec<(RectF, BarHit)> {
    let mut v: Vec<(RectF, BarHit)> = has_room(p.start).then_some((p.start, BarHit::Start)).into_iter().collect();
    v.extend(p.search.map(|r| (r, BarHit::Search)));
    v.extend(p.tasks.iter().enumerate().map(|(i, r)| (*r, BarHit::Task(i))));
    v.extend(p.more.map(|r| (r, BarHit::More)));
    v.extend(p.chevron.map(|r| (r, BarHit::Chevron)));
    v.extend(p.tray.iter().enumerate().map(|(i, r)| (*r, BarHit::Tray(i))));
    v.extend(p.mic.map(|r| (r, BarHit::Mic)));
    v.extend(p.net.map(|r| (r, BarHit::Net)));
    v.extend(p.sound.map(|r| (r, BarHit::Sound)));
    v.extend(p.quick.map(|r| (r, BarHit::Quick)));
    v.extend(p.lang.map(|r| (r, BarHit::Lang)));
    v.extend(p.battery.map(|r| (r, BarHit::Battery)));
    v.extend(p.clock.map(|r| (r, BarHit::Clock)));
    v.extend(p.desktop.map(|r| (to_the_end(r), BarHit::Desktop)));
    v
}

/// Whether a part takes any room (Start can be switched off).
fn has_room(r: RectF) -> bool {
    r.w > 0.0 && r.h > 0.0
}

pub(super) fn hit_at(hits: &[(RectF, BarHit)], x: f32, y: f32) -> Option<BarHit> {
    hits.iter().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, h)| *h)
}

/// The lit rim's line, `inset` inside the glass: round one corner, along the
/// side facing the middle of the screen, and round the other.
fn rim_path(body: RectF, radius: f32, inset: f32, side: Side) -> Vec<Vector2> {
    const ARC_STEPS: usize = 16;
    let len = if side.is_vertical() { body.h } else { body.w };
    let r = radius - inset;
    // One corner: from deep inside up to the lit side.
    let corner = |i: usize| {
        let t = FRAC_PI_2 * i as f32 / ARC_STEPS as f32;
        (radius - r * t.sin(), radius - r * t.cos())
    };
    let start = (0..=ARC_STEPS).map(corner);
    let end = (0..=ARC_STEPS).rev().map(corner).map(|(d, a)| (d, len - a));
    start.chain(end).map(|(d, a)| rim_point(body, d, a, side)).collect()
}

/// The point `depth` below the lit side and `along` it.
fn rim_point(body: RectF, depth: f32, along: f32, side: Side) -> Vector2 {
    match side {
        Side::Left => Vector2 { x: body.x + body.w - depth, y: body.y + along },
        Side::Right => Vector2 { x: body.x + depth, y: body.y + along },
        Side::Top => Vector2 { x: body.x + along, y: body.y + body.h - depth },
        Side::Bottom => Vector2 { x: body.x + along, y: body.y + depth },
    }
}

/// How the dock is drawn; `hair` is one physical pixel (DIP).
struct Look<'a> {
    theme: &'a Theme,
    side: Side,
    lens: Lens,
    hair: f32,
    /// The icon size chosen (see `icon_scale`).
    icons: f32,
    hover_radius: f32,
    zoom_enabled: bool,
    status: f32,
    hovered: Option<BarHit>,
    /// Its corners (DIP): square while it lies flat.
    radius: f32,
}

impl Look<'_> {
    /// How much an icon in `cell` has grown: its size, and the pointer.
    fn zoom(&self, cell: RectF) -> f32 {
        icon_zoom(cell, self.side, self.icons, self.lens)
    }
}

fn icon_zoom(cell: RectF, side: Side, icons: f32, lens: Lens) -> f32 {
    let (centre, len) = if side.is_vertical() { (cell.y + cell.h / 2.0, cell.h) } else { (cell.x + cell.w / 2.0, cell.w) };
    let wanted = icons * lens.scale(centre, button_width(icons, lens.gap));
    wanted.min((len - WAVE_GAP) / ICON).max(icons)
}

/// Expand the buttons themselves so drawing, hit testing and previews all
/// follow the same wave. The tray and the overflow button stay in place.
fn magnify(parts: &mut DockParts, side: Side, icons: f32, lens: Lens) {
    if lens.strength <= 0.0 { return; }
    let vertical = side.is_vertical();
    let along = |r: RectF| if vertical { (r.y, r.h) } else { (r.x, r.w) };
    let start = along(parts.start).0;
    let last = parts.tasks.last().copied().or(parts.search).unwrap_or(parts.start);
    let (at, len) = along(last);
    let button = button_width(icons, lens.gap);
    let edge = |v| lens.boundary(v, button, start, at + len);
    for r in std::iter::once(&mut parts.start).chain(parts.search.iter_mut()).chain(parts.tasks.iter_mut()) {
        if !has_room(*r) { continue; }
        let (a, w) = along(*r);
        let (left, right) = (edge(a), edge(a + w));
        if vertical {
            r.y = left;
            r.h = right - left;
        } else {
            r.x = left;
            r.w = right - left;
        }
        let growth = icon_zoom(*r, side, icons, lens) / icons - 1.0;
        let rise = lift(icons) * growth;
        if vertical {
            r.w += rise;
            if side == Side::Right { r.x -= rise; }
        } else {
            r.h += rise;
            if side == Side::Bottom { r.y -= rise; }
        }
    }
}

/// The pointer may have left, but the lens still has a position as it
/// shrinks. Use that position for both drawing and clipping.
fn wave_target(hits: &[(RectF, BarHit)], side: Side, lens: Lens) -> Option<BarHit> {
    if lens.strength <= 0.0 { return None; }
    hits.iter().find_map(|(cell, hit)| {
        let (start, len) = if side.is_vertical() { (cell.y, cell.h) } else { (cell.x, cell.w) };
        (matches!(hit, BarHit::Start | BarHit::Search | BarHit::Task(_))
            && lens.at >= start && lens.at < start + len).then_some(*hit)
    })
}

/// Follow the moving icon centre, leaving the running indicator at rest.
fn raised_highlight(cell: RectF, side: Side, zoom: f32) -> RectF {
    let (along, across) = if side.is_vertical() { (cell.h, cell.w) } else { (cell.w, cell.h) };
    let size = (ICON * zoom + 8.0).min(along - 1.0).min(across - 2.0);
    centred(cell, size)
}

fn paint_hover(p: &mut Painter, cell: RectF, hit: BarHit, look: &Look) {
    if look.zoom_enabled && look.hovered == Some(hit) {
        let r = raised_highlight(cell, look.side, look.zoom(cell));
        let Rgba(red, green, blue, _) = look.theme.text;
        p.round_rect(r, look.hover_radius.min(r.w / 2.0), Rgba(red, green, blue, (HOVER_ALPHA as f32 * look.lens.strength).round() as u8));
    }
}

/// Limit the extra window region to the pixels the highlight or badge can
/// occupy. One DIP covers rounding on fractional display scales.
fn icon_extension(cell: RectF, side: Side, zoom: f32, badge: bool, highlight: bool) -> RectF {
    let size = if highlight { raised_highlight(cell, side, zoom).w } else { ICON * zoom };
    let mut r = centred(cell, size + 2.0);
    if badge {
        r.y -= BADGE_OVER;
        r.h += BADGE_OVER;
        r.w += BADGE_OVER;
    }
    r
}

fn icon_slot(cell: RectF, zoom: f32, scale: f32) -> RectF {
    let px = super::icons::dock_icon_px(ICON * zoom, scale) as u32;
    cell.centred_pixels(px, px, scale)
}

fn status_scale(requested: f32, thickness: f32) -> f32 {
    requested.clamp(0.75, 1.5).min((thickness - 2.0 * HIGHLIGHT_EDGE) / (2.0 * LINE_H))
}

fn paint(p: &mut Painter, parts: &DockParts, body: RectF, scene: &BarScene, look: &Look) {
    let (theme, side, hair) = (look.theme, look.side, look.hair);
    // The glass catches the light on the side facing the middle of the
    // screen; the light follows the corners round and dies away there.
    let (lit, dark) = (rim_point(body, 0.0, 0.0, side), rim_point(body, look.radius, 0.0, side));
    p.fading_stroke(&rim_path(body, look.radius, hair / 2.0, side), hair, RIM, lit, dark);
    if has_room(parts.start) {
        windows_logo(p, parts.start, logo_colours(scene.start_logo, scene.accent), look.zoom(parts.start));
    }
    if let Some(cell) = parts.search {
        p.icon(GLYPH_SEARCH, cell, SEARCH_ICON * look.zoom(cell), theme.text);
    }
    for (i, (cell, t)) in parts.tasks.iter().zip(&scene.tasks).enumerate() {
        task(p, *cell, i, t, scene.accent, look);
    }
    if let Some(more) = parts.more {
        p.icon(GLYPH_MORE, more, ICON * 0.75 * look.icons, theme.text);
    }
    let faint = Rgba(theme.subtext.0, theme.subtext.1, theme.subtext.2, 0x50);
    let d = parts.divider;
    let line = if side.is_vertical() {
        RectF { x: d.x + d.w * 0.3, y: d.y + d.h / 2.0, w: d.w * 0.4, h: 1.0 }
    } else {
        RectF { x: d.x + d.w / 2.0, y: d.y + d.h * 0.3, w: 1.0, h: d.h * 0.4 }
    };
    if d.w > 0.0 && d.h > 0.0 {
        p.round_rect(line, 0.5, faint);
    }
    let scale = look.status;
    if let (Some(cell), Some(open)) = (parts.chevron, scene.chevron) {
        p.icon(chevron_glyph(side, open), cell, CHEVRON * scale, theme.text);
    }
    for (cell, bmp) in parts.tray.iter().zip(&scene.tray) {
        if let Some(bmp) = bmp {
            let px = super::icons::dock_icon_px(TRAY_ICON * scale, 1.0 / look.hair) as u32;
            p.scaled_image(bmp, cell.centred_pixels(px, px, 1.0 / look.hair));
        }
    }
    if let (Some(cell), Some(m)) = (parts.mic, scene.mic) {
        let (glyph, color) = mic_look(m, scene.accent, theme);
        p.icon(glyph, cell, MIC_ICON * scale, color);
    }
    if let (Some(cell), Some(l)) = (parts.lang, &scene.lang) {
        language(p, cell, theme, l, side.is_vertical(), scale);
    }
    if let Some(cell) = parts.net {
        let icon = scene.net.map(|n| net_look(n, theme));
        match (icon, scene.net_rates) {
            (_, Some(rates)) => net_speed(p, cell, icon, rates, theme, side.is_vertical(), scale),
            (Some((glyph, color)), None) => p.icon(glyph, cell, MIC_ICON * scale, color),
            (None, None) => {}
        }
    }
    if let (Some(cell), Some(s)) = (parts.sound, scene.sound) {
        p.icon(s.glyph(), cell, MIC_ICON * scale, theme.text);
    }
    if let Some(cell) = parts.quick.filter(|_| scene.quick) {
        p.icon(GLYPH_QUICK, cell, MIC_ICON * scale, theme.text);
    }
    if let (Some(cell), Some(level)) = (parts.battery, scene.battery) {
        battery(p, cell, level, theme, side.is_vertical(), scale);
    }
    if let (Some(cell), Some(now)) = (parts.clock, &scene.clock) {
        clock(p, cell, theme, now, scale);
    }
    if let Some(cell) = parts.desktop.filter(|_| scene.desktop_line) {
        p.round_rect(desktop_mark(cell, side), 1.0, faint);
    }
}

/// The "Show desktop" strip's short line across the dock, like the divider.
fn desktop_mark(cell: RectF, side: Side) -> RectF {
    const W: f32 = 2.0;
    if side.is_vertical() {
        RectF { x: cell.x + cell.w * 0.35, y: cell.y + (cell.h - W) / 2.0, w: cell.w * 0.3, h: W }
    } else {
        RectF { x: cell.x + (cell.w - W) / 2.0, y: cell.y + cell.h * 0.35, w: W, h: cell.h * 0.3 }
    }
}

/// One app's button: its background when in front or flashing, its icon
/// (or a plain app glyph), and the running pill.
fn task(p: &mut Painter, cell: RectF, index: usize, t: &TaskCell, accent: Rgba, look: &Look) {
    let (theme, side) = (look.theme, look.side);
    // Windows can request attention without posting a notification.
    let back = if t.flashing {
        Some(Rgba(accent.0, accent.1, accent.2, FLASH_ALPHA))
    } else if t.badge.is_some() && t.active && !look.zoom_enabled {
        Some(Rgba(theme.text.0, theme.text.1, theme.text.2, ACTIVE_ALPHA))
    } else {
        None
    };
    let zoom = look.zoom(cell);
    let hl = resting_highlight(cell, side, look.icons, zoom);
    if let Some(c) = back {
        let plate = if look.zoom_enabled { raised_highlight(cell, side, zoom) } else { hl };
        p.round_rect(plate, look.hover_radius.min(plate.w.min(plate.h) / 2.0), c);
    } else if t.badge.is_some() {
        paint_hover(p, cell, BarHit::Task(index), look);
    }
    // Snap the resting bitmap and the fully raised icon. Keep intermediate
    // frames continuous so small changes in size don't cause a one-pixel hop.
    let icon = if zoom == look.icons {
        icon_slot(cell, zoom, 1.0 / look.hair)
    } else if look.lens.strength == 1.0 {
        let px = (ICON * zoom / look.hair).round() as u32;
        cell.centred_pixels(px, px, 1.0 / look.hair)
    } else {
        centred(cell, ICON * zoom)
    };
    match (&t.icon, &t.large) {
        (_, Some(large)) if zoom >= look.icons * ZOOM_MIN => p.scaled_image(large, icon),
        (Some(bmp), _) => p.scaled_image(bmp, icon),
        (None, _) => p.icon(GLYPH_APP, icon, ICON * 0.8 * zoom, theme.subtext),
    }
    match &t.badge {
        Some(Badge::Count(n)) => {
            let height = badge_height(look.icons);
            let mut st = TextStyle { size: (height * 0.72).round(), weight: 700, color: Rgba(255, 255, 255, 255), align: Align::Center, ..TextStyle::default() };
            let mut width = p.text_width(n, &st);
            let room = (cell.w - 6.0).max(1.0);
            if width > room {
                st.size = (st.size * room / width).floor().max(8.0);
                width = p.text_width(n, &st);
            }
            let r = badge_rect(cell, icon, height, width);
            p.round_rect(r, height / 2.0, BADGE_COLOR);
            p.text(n, r, &st);
        }
        Some(Badge::Dot) => {
            let (x, y) = (icon.x + icon.w - 1.5, icon.y + 1.5);
            p.circle(x, y, 4.0, BADGE_COLOR);
        }
        None => {}
    }
    if t.running {
        let c = if t.active { accent } else { theme.subtext };
        let pill = pill_rect(hl, side, t.active);
        p.round_rect(pill, PILL_THICK / 2.0, c);
    }
}

/// Use the resting size so the digits stay sharp during magnification.
fn badge_height(icons: f32) -> f32 {
    (ICON * icons * 0.5).round().clamp(16.0, 24.0)
}

/// Keep the label inside its own button even at the tightest spacing.
fn badge_rect(cell: RectF, icon: RectF, h: f32, text_width: f32) -> RectF {
    let w = (text_width.ceil() + 8.0).max(h).min(cell.w - 2.0);
    let right = (icon.x + icon.w + BADGE_OVER).min(cell.x + cell.w - 1.0);
    let x = (right - w).max(cell.x + 1.0);
    let y = (icon.y - BADGE_OVER).max(cell.y + 1.0);
    RectF { x, y, w, h }
}

/// The square behind an icon grows up to the gap between buttons.
fn highlight_rect(cell: RectF, side: Side, zoom: f32) -> RectF {
    let (across, along) = if side.is_vertical() { (cell.w, cell.h) } else { (cell.h, cell.w) };
    let gap = if zoom > 1.0 { ZOOM_APART } else { HIGHLIGHT_APART };
    let size = (HIGHLIGHT * zoom).min(along - gap);
    centred(cell, size.min(across - 2.0 * HIGHLIGHT_EDGE))
}

/// The highlight of a part that is longer than its neighbours: nearly the
/// cell's whole length, but only `thick` across, however much the dock swells.
fn wide_highlight(cell: RectF, side: Side, thick: f32) -> RectF {
    if side.is_vertical() {
        RectF { x: cell.x + (cell.w - thick) / 2.0, y: cell.y + WIDE_INSET, w: thick, h: cell.h - 2.0 * WIDE_INSET }
    } else {
        RectF { x: cell.x + WIDE_INSET, y: cell.y + (cell.h - thick) / 2.0, w: cell.w - 2.0 * WIDE_INSET, h: thick }
    }
}

/// A tray button follows the full dock height, with equal margins above
/// and below. Preserve its width and the gaps between neighbouring buttons.
fn tray_highlight(cell: RectF, side: Side, zoom: f32) -> RectF {
    let (along, across) = if side.is_vertical() { (cell.h, cell.w) } else { (cell.w, cell.h) };
    let size = (across - 2.0 * HIGHLIGHT_EDGE).max(2.0 * LINE_H * zoom + 2.0).min(across);
    if along > TRAY_W * zoom {
        return wide_highlight(cell, side, size);
    }
    let width = along - HIGHLIGHT_APART;
    let (w, h) = if side.is_vertical() { (size, width) } else { (width, size) };
    RectF { x: cell.x + (cell.w - w) / 2.0, y: cell.y + (cell.h - h) / 2.0, w, h }
}

/// The battery's icon and the start of its percentage, centred together.
fn battery_spots(cell: RectF, text_w: f32, zoom: f32) -> (RectF, f32) {
    let (icon, gap) = (BATTERY_ICON * zoom, BATTERY_GAP * zoom);
    let x = cell.x + (cell.w - icon - gap - text_w) / 2.0;
    (RectF { x, w: icon, ..cell }, x + icon + gap)
}

/// The network icon (if it shows) and the start of its speed, centred
/// together.
fn speed_spots(cell: RectF, icon: bool, text_w: f32, zoom: f32) -> (RectF, f32) {
    let icon_size = MIC_ICON * zoom;
    let icon_w = if icon { icon_size + SPEED_GAP * zoom } else { 0.0 };
    let x = cell.x + (cell.w - icon_w - text_w) / 2.0;
    (RectF { x, w: icon_size, ..cell }, x + icon_w)
}

/// Hover space is added only during the animation.
fn dock_thickness(chosen: f32, icons: f32) -> f32 {
    chosen.max((ICON * icons + 2.0 * HIGHLIGHT_EDGE + ICON_ROOM - rest_swell()).ceil())
}

/// Keep the resting row compact. The wave borrows space from neighbours.
fn button_width(icons: f32, gap: f32) -> f32 {
    ICON * icons + gap
}

/// Undo only the rise, keeping the horizontal movement. The hover plate
/// and the running indicator stay level even when the icon clears the glass.
fn resting_highlight(mut cell: RectF, side: Side, icons: f32, zoom: f32) -> RectF {
    let rise = lift(icons) * (zoom / icons - 1.0);
    if side.is_vertical() {
        cell.w -= rise;
        if side == Side::Right { cell.x += rise; }
    } else {
        cell.h -= rise;
        if side == Side::Bottom { cell.y += rise; }
    }
    // The width follows the available slot. Its height stays the same
    // even when a neighbouring icon borrows some of that width.
    let mut base = cell;
    let plate = ICON * icons + 12.0;
    if side.is_vertical() {
        base.y += (cell.h - plate) / 2.0;
        base.h = plate;
    } else {
        base.x += (cell.w - plate) / 2.0;
        base.w = plate;
    }
    let mut hl = app_highlight(base, side, icons);
    let gap = if icons > 1.0 { ZOOM_APART } else { HIGHLIGHT_APART };
    if side.is_vertical() {
        hl.h = hl.h.min(cell.h - gap);
        hl.y = cell.y + (cell.h - hl.h) / 2.0;
    } else {
        hl.w = hl.w.min(cell.w - gap);
        hl.x = cell.x + (cell.w - hl.w) / 2.0;
    }
    hl
}

/// Thin or tightly spaced buttons may need a little extra room on the
/// screen edge for the indicator. Leave the icon centred in its cell.
fn app_highlight(cell: RectF, side: Side, zoom: f32) -> RectF {
    let mut hl = highlight_rect(cell, side, zoom);
    let extra = (ICON * zoom / 2.0 + PILL_THICK + 2.0 - hl.w / 2.0).max(0.0);
    if side.is_vertical() {
        hl.w += extra;
        if side == Side::Left { hl.x -= extra; }
    } else {
        hl.h += extra;
        if side == Side::Top { hl.y -= extra; }
    }
    hl
}

/// The outside edge of the indicator is flush with the button's edge.
fn pill_rect(hl: RectF, side: Side, active: bool) -> RectF {
    let len = if active { PILL_ACTIVE } else { PILL_RUNNING };
    if side.is_vertical() {
        let x = if side == Side::Left { hl.x } else { hl.x + hl.w - PILL_THICK };
        RectF { x, y: hl.y + (hl.h - len) / 2.0, w: PILL_THICK, h: len }
    } else {
        let y = if side == Side::Top { hl.y } else { hl.y + hl.h - PILL_THICK };
        RectF { x: hl.x + (hl.w - len) / 2.0, y, w: len, h: PILL_THICK }
    }
}

/// The Start squares' colours: top left, top right, bottom left, bottom right.
fn logo_colours(logo: StartLogo, accent: Rgba) -> [Rgba; 4] {
    match logo {
        StartLogo::Accent => [accent; 4],
        // Windows' blue, light at the top left and deepest at the bottom right.
        StartLogo::Windows => [Rgba(0x4C, 0xC2, 0xFF, 0xFF), Rgba(0x2B, 0xA4, 0xF5, 0xFF), Rgba(0x1A, 0x92, 0xEC, 0xFF), Rgba(0x00, 0x78, 0xD4, 0xFF)],
    }
}

/// Four squares, centred in the Start cell.
fn windows_logo(p: &mut Painter, cell: RectF, colours: [Rgba; 4], zoom: f32) {
    let size = LOGO * zoom;
    let sq = (size - LOGO_GAP) / 2.0;
    let x0 = cell.x + (cell.w - size) / 2.0;
    let y0 = cell.y + (cell.h - size) / 2.0;
    for ((dx, dy), c) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].into_iter().zip(colours) {
        let r = RectF { x: x0 + dx * (sq + LOGO_GAP), y: y0 + dy * (sq + LOGO_GAP), w: sq, h: sq };
        p.round_rect(r, 1.5, c);
    }
}

/// Wi-Fi by its bars, a cable when wired, a faint Wi-Fi when offline.
fn net_look(n: Net, theme: &Theme) -> (char, Rgba) {
    match n {
        Net::Wifi(Some(0 | 1)) => (GLYPH_WIFI_1, theme.text),
        Net::Wifi(Some(2)) => (GLYPH_WIFI_2, theme.text),
        Net::Wifi(Some(3)) => (GLYPH_WIFI_3, theme.text),
        Net::Wifi(_) => (GLYPH_WIFI, theme.text),
        Net::Wired => (GLYPH_WIRED, theme.text),
        Net::Offline => (GLYPH_WIFI, theme.subtext),
    }
}

/// Red while muted, the accent while an app listens.
fn mic_look(m: Mic, accent: Rgba, theme: &Theme) -> (char, Rgba) {
    match m {
        Mic { muted: true, .. } => (GLYPH_MIC_OFF, MUTED),
        Mic { in_use: true, .. } => (GLYPH_MIC, accent),
        _ => (GLYPH_MIC, theme.text),
    }
}

/// The battery icon (green while charging) and its percentage: side by side,
/// or the icon over the percentage on a narrow dock.
fn battery(p: &mut Painter, cell: RectF, (pct, charging): (u8, bool), theme: &Theme, narrow: bool, zoom: f32) {
    let (glyph, color) = (battery_glyph(pct, charging), battery_color(charging, theme));
    let label = format!("{pct}%");
    let mid = cell.y + cell.h / 2.0;
    let line = LINE_H * zoom;
    let size = TEXT_SIZE * zoom;
    if narrow {
        let st = TextStyle { size, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.icon(glyph, RectF { y: mid - line, h: line, ..cell }, BATTERY_ICON * zoom, color);
        p.text(&label, RectF { y: mid, h: line, ..cell }, &st);
    } else {
        let st = TextStyle { size, color: theme.text, align: Align::Left, ..TextStyle::default() };
        let (icon, x) = battery_spots(cell, p.text_width(&label, &st), zoom);
        p.icon(glyph, icon, BATTERY_ICON * zoom, color);
        p.text(&label, RectF { x, y: mid - line / 2.0, w: cell.x + cell.w - x, h: line }, &st);
    }
}

/// Time over date, centred in its cell.
/// The language over its region, like the clock; just the language down a side.
fn language(p: &mut Painter, cell: RectF, theme: &Theme, l: &super::lang::LangLabel, vertical: bool, zoom: f32) {
    let st = TextStyle { size: TEXT_SIZE * zoom, color: theme.text, align: Align::Center, ..TextStyle::default() };
    let mid = cell.y + cell.h / 2.0;
    let line = LINE_H * zoom;
    if vertical || l.region.is_empty() {
        p.text(&l.lang, RectF { y: mid - line / 2.0, h: line, ..cell }, &st);
        return;
    }
    let sub = TextStyle { color: theme.subtext, ..st.clone() };
    p.text(&l.lang, RectF { y: mid - line, h: line, ..cell }, &st);
    p.text(&l.region, RectF { y: mid, h: line, ..cell }, &sub);
}

/// The network's speed down and up, beside its icon (under it down a side),
/// or alone when the icon is off.
fn net_speed(p: &mut Painter, cell: RectF, icon: Option<(char, Rgba)>, rates: (f64, f64), theme: &Theme, vertical: bool, zoom: f32) {
    let (down, up) = super::net::speed_lines(rates);
    let size = SPEED_TEXT * zoom;
    let tray = TRAY_W * zoom;
    let (spot, rest, align) = if vertical {
        let top = if icon.is_some() { tray } else { 0.0 };
        (RectF { h: tray, ..cell }, RectF { y: cell.y + top, h: cell.h - top, ..cell }, Align::Center)
    } else {
        // Icon and lines centred together, the arrows lined up.
        let st = TextStyle { size, ..TextStyle::default() };
        let text_w = p.text_width(&down, &st).max(p.text_width(&up, &st)).ceil();
        let (spot, x) = speed_spots(cell, icon.is_some(), text_w, zoom);
        (spot, RectF { x, w: text_w + 1.0, ..cell }, Align::Left)
    };
    if let Some((glyph, color)) = icon {
        p.icon(glyph, spot, MIC_ICON * zoom, color);
    }
    let st = TextStyle { size, color: theme.text, align, ..TextStyle::default() };
    let (mid, line) = (rest.y + rest.h / 2.0, (SPEED_TEXT + 3.0) * zoom);
    p.text(&down, RectF { y: mid - line, h: line, ..rest }, &st);
    p.text(&up, RectF { y: mid, h: line, ..rest }, &TextStyle { color: theme.subtext, ..st.clone() });
}

fn clock(p: &mut Painter, cell: RectF, theme: &Theme, (time, date): &(String, String), zoom: f32) {
    let st = TextStyle { size: TEXT_SIZE * zoom, color: theme.text, align: Align::Center, ..TextStyle::default() };
    let sub = TextStyle { color: theme.subtext, ..st.clone() };
    let mid = cell.y + cell.h / 2.0;
    let line = LINE_H * zoom;
    p.text(time, RectF { y: mid - line, h: line, ..cell }, &st);
    p.text(date, RectF { y: mid, h: line, ..cell }, &sub);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_dock_comes_in_front_after_it_moved_and_its_strip_always() {
        assert!(comes_forward(Place::Out, true) && !comes_forward(Place::Out, false));
        assert!(comes_forward(Place::Tucked, true) && comes_forward(Place::Tucked, false));
        // Nothing is shown over a fullscreen app.
        assert!(!comes_forward(Place::Gone, true));
    }

    /// Why the dock keeps its place in front when it moves (#194): a window
    /// put behind the first of two topmost ones becomes topmost itself.
    /// cargo test live_a_window_put_between -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_a_window_put_between_topmost_ones_stays_on_top() {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongW, WINDOW_EX_STYLE, WS_EX_NOACTIVATE};
        let make = |ex: WINDOW_EX_STYLE| unsafe { CreateWindowExW(ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("Static"), w!(""), WS_POPUP, 0, 0, 1, 1, None, None, None, None).unwrap() };
        let topmost = |h: HWND| unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let (dock, other, app) = (make(WS_EX_TOPMOST), make(WS_EX_TOPMOST), make(WINDOW_EX_STYLE(0)));
        unsafe {
            let first = |h: HWND| SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, keep).unwrap();
            first(dock);
            first(other);
            println!("at first topmost: {}", topmost(app));
            // The dock jumps in front just before the window is put behind it.
            first(dock);
            SetWindowPos(app, Some(dock), 0, 0, 0, 0, keep).unwrap();
            println!("behind the dock, with another below: topmost {}", topmost(app));
            for h in [dock, other, app] {
                DestroyWindow(h).unwrap();
            }
        }
    }

    use super::*;

    const MIC_TEST_ACCENT: Rgba = Rgba(1, 2, 3, 0xFF);

    #[test]
    fn the_network_button_shows_its_signal() {
        let t = Theme::default();
        assert_eq!(net_look(Net::Wifi(Some(4)), &t).0, GLYPH_WIFI);
        assert_eq!(net_look(Net::Wifi(None), &t).0, GLYPH_WIFI);
        assert_eq!(net_look(Net::Wifi(Some(1)), &t).0, GLYPH_WIFI_1);
        assert_eq!(net_look(Net::Wifi(Some(3)), &t).0, GLYPH_WIFI_3);
        assert_eq!(net_look(Net::Wired, &t), (GLYPH_WIRED, t.text));
        assert_eq!(net_look(Net::Offline, &t), (GLYPH_WIFI, t.subtext));
    }

    #[test]
    fn a_full_width_dock_lies_flat_on_the_edge_with_square_corners() {
        assert_eq!(flat(true, 8.0), (0.0, 0.0), "like Windows' own taskbar (#37)");
        assert_eq!(flat(false, 8.0), (8.0, DOCK_RADIUS));
    }

    #[test]
    fn the_speaker_shows_the_level_in_waves_and_a_cross_when_muted() {
        let at = |level, muted| Sound::of(level, muted).glyph();
        assert_eq!(at(0.5, true), GLYPH_SOUND_MUTED);
        assert_eq!(at(0.0, false), GLYPH_SOUND[0]);
        assert_eq!(at(0.2, false), GLYPH_SOUND[1]);
        assert_eq!(at(0.5, false), GLYPH_SOUND[2]);
        assert_eq!(at(1.0, false), GLYPH_SOUND[3]);
        // A level the glyph can't show doesn't count as a change.
        assert_eq!(Sound::of(0.50, false), Sound::of(0.52, false));
        assert_ne!(Sound::of(0.50, false), Sound::of(0.50, true));
    }

    #[test]
    fn status_icons_use_the_requested_scale_with_room_for_both_clock_lines() {
        for scale in [0.75, 1.0, 1.25, 1.5] {
            assert_eq!(status_scale(scale, 62.0), scale);
            assert!(status_scale(scale, 42.0) * LINE_H * 2.0 <= 34.0);
        }
        for (dpi, pixels) in [(1.0, 16), (1.25, 20), (1.5, 24), (2.0, 32)] {
            assert_eq!(super::super::icons::dock_icon_px(TRAY_ICON, dpi), pixels);
        }
    }

    #[test]
    fn tray_highlights_follow_the_dock_height_on_each_edge() {
        for side in [Side::Bottom, Side::Top, Side::Left, Side::Right] {
            for (across, expected) in [(30.0, 30.0), (40.0, 34.0), (48.0, 40.0), (76.0, 68.0)] {
                for along in [26.0, TRAY_W, 48.0, 74.0] {
                    let (w, h) = if side.is_vertical() { (across, along) } else { (along, across) };
                    let cell = RectF { x: 31.5, y: 12.0, w, h };
                    let hl = tray_highlight(cell, side, 1.0);
                    let (len, thickness) = if side.is_vertical() { (hl.h, hl.w) } else { (hl.w, hl.h) };
                    assert_eq!(thickness, expected);
                    assert_eq!(len, along - if along > TRAY_W { 6.0 } else { 4.0 });
                    assert_eq!(hl.x + hl.w / 2.0, cell.x + w / 2.0);
                    assert_eq!(hl.y + hl.h / 2.0, cell.y + h / 2.0);
                }
            }
        }
    }

    #[test]
    fn the_start_logo_takes_the_accent_or_windows_blue() {
        assert_eq!(logo_colours(StartLogo::Accent, MIC_TEST_ACCENT), [MIC_TEST_ACCENT; 4]);
        let blue = logo_colours(StartLogo::Windows, MIC_TEST_ACCENT);
        // Light at the top left, darkest at the bottom right, all blue.
        assert!(blue[0].2 >= blue[1].2 && blue[1].2 >= blue[3].2);
        assert!(blue[0].1 > blue[3].1);
        assert!(blue.iter().all(|c| c.2 > c.0 && c.3 == 0xFF));
    }

    #[test]
    fn the_rim_runs_round_both_corners_without_a_gap() {
        let body = RectF { x: 2.0, y: 10.0, w: 40.0, h: 200.0 };
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            let pts = rim_path(body, 14.0, 0.5, side);
            // Depth below the lit side, and distance along it.
            let at = |v: &Vector2| match side {
                Side::Left => (42.0 - v.x, v.y - 10.0, 200.0),
                Side::Right => (v.x - 2.0, v.y - 10.0, 200.0),
                Side::Top => (210.0 - v.y, v.x - 2.0, 40.0),
                Side::Bottom => (v.y - 10.0, v.x - 2.0, 40.0),
            };
            let (first, last) = (at(&pts[0]), at(&pts[pts.len() - 1]));
            let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
            assert!(near(first.0, 14.0) && near(first.1, 0.5), "{side:?} {first:?}");
            assert!(near(last.0, 14.0) && near(last.1, last.2 - 0.5), "{side:?} {last:?}");
            assert!(pts.iter().map(at).any(|(d, a, _)| near(d, 0.5) && near(a, 14.0)), "{side:?}");
            // Every point stays inside the glass's rounded corners.
            for (d, a, len) in pts.iter().map(at) {
                let into = a.min(len - a);
                if d < 14.0 && into < 14.0 {
                    let r = ((14.0 - d).powi(2) + (14.0 - into).powi(2)).sqrt();
                    assert!((r - 13.5).abs() < 1e-3, "{side:?} {r}");
                }
            }
        }
    }

    #[test]
    fn shoulders_meet_the_body_on_a_whole_pixel_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
            let px = whole_px_dip(SHOULDER, scale) * scale;
            assert!((px - px.round()).abs() < 1e-3, "{scale}: {px}");
            assert!((px - SHOULDER * scale).abs() <= 0.51, "{scale}: {px}");
        }
    }

    #[test]
    fn the_chevron_points_into_the_screen_and_back_when_open() {
        let (up, down, left, right) = ('\u{E96D}', '\u{E96E}', '\u{E96F}', '\u{E970}');
        assert_eq!(chevron_glyph(Side::Bottom, false), up);
        assert_eq!(chevron_glyph(Side::Bottom, true), down);
        assert_eq!(chevron_glyph(Side::Top, false), down);
        assert_eq!(chevron_glyph(Side::Left, false), right);
        assert_eq!(chevron_glyph(Side::Left, true), left);
        assert_eq!(chevron_glyph(Side::Right, false), left);
    }

    #[test]
    fn a_secondary_dock_without_a_tray_keeps_only_the_clock_after_apps() {
        let make = || BarScene {
            clock: Some(("16:00".into(), "17/12/2026".into())),
            accent: Theme::default().accent, hover: None, search: true, start: true, start_logo: StartLogo::Accent,
            mic: Some(Mic { muted: false, in_use: false }),
            lang: Some(super::super::lang::LangLabel { lang: "ZHO".into(), region: "CN".into() }),
            battery: Some((80, true)), net: Some(Net::Wired), net_rates: Some((1.0, 2.0)),
            sound: Some(Sound::of(0.5, false)), quick: true, tray: vec![None], chevron: Some(false),
            desktop: true, desktop_line: true,
            tasks: vec![TaskCell { icon: None, large: None, running: true, active: false, flashing: false, badge: None }],
        };
        let main = make().with_tray(true);
        let second = make().with_tray(false);
        assert!(main.mic.is_some() && main.quick && main.desktop && main.tray.len() == 1);
        assert_eq!(second.clock, main.clock);
        assert!(second.start && second.search && second.tasks.len() == 1);
        assert!(second.tray.is_empty() && second.chevron.is_none());
        assert!(second.mic.is_none() && second.lang.is_none() && second.battery.is_none());
        assert!(second.net.is_none() && second.net_rates.is_none() && second.sound.is_none());
        assert!(!second.quick && !second.desktop && !second.desktop_line);
    }

    #[test]
    fn hits_find_the_part_under_the_pointer() {
        let parts = layout_dock(48.0, 1536.0, false, Contents { battery: true, clock: true, ..Contents::default() }, BUTTON_W);
        let hits = hits_of(&parts);
        assert_eq!(hit_at(&hits, parts.start.x + 1.0, 24.0), Some(BarHit::Start));
        assert_eq!(hit_at(&hits, parts.battery.unwrap().x + 1.0, 24.0), Some(BarHit::Battery));
        assert_eq!(parts.mic, None);
        let theme = Theme::default();
        let look = |muted, in_use| mic_look(Mic { muted, in_use }, MIC_TEST_ACCENT, &theme);
        assert_eq!((look(true, true), look(false, true)), ((GLYPH_MIC_OFF, MUTED), (GLYPH_MIC, MIC_TEST_ACCENT)));
        assert_eq!(look(false, false), (GLYPH_MIC, theme.text));
        assert_eq!(hit_at(&hits, parts.clock.unwrap().x + 1.0, 24.0), Some(BarHit::Clock));
        assert_eq!(hit_at(&hits, parts.divider.x + 1.0, 24.0), None);
        assert_eq!(hit_at(&hits, 1.0, 24.0), None);
        let parts = layout_dock(48.0, 1536.0, false, Contents { desktop: true, ..Contents::default() }, BUTTON_W);
        assert_eq!(hit_at(&hits_of(&parts), parts.desktop.unwrap().x + 1.0, 24.0), Some(BarHit::Desktop));
        assert_eq!(hit_at(&hits_of(&parts), parts.len - 0.5, 24.0), Some(BarHit::Desktop), "to the very end");
    }

    #[test]
    fn a_wave_lifts_the_middle_and_moves_its_neighbours_apart() {
        let mut p = layout_dock(56.0, 1200.0, false, Contents { tasks: 9, clock: true, ..Contents::default() }, button_width(1.3, 12.0));
        let rest = p.clone();
        let r = p.tasks[4];
        let lens = Lens::full(r.x + r.w / 2.0);
        magnify(&mut p, Side::Bottom, 1.3, lens);
        assert!(p.tasks[4].y < p.tasks[3].y && p.tasks[3].y < p.tasks[2].y);
        assert!(p.tasks[3].x < rest.tasks[3].x && p.tasks[5].x > rest.tasks[5].x);
        assert_eq!(p.clock, rest.clock);
        assert_eq!(hit_at(&hits_of(&p), lens.at, 20.0), Some(BarHit::Task(4)));
    }

    #[test]
    fn the_running_indicator_clears_the_icon_on_every_side() {
        // Every thickness Settings offers, on every side.
        for thick in [32.0, 40.0, 48.0, 72.0] {
            for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
                let cell = if side.is_vertical() { RectF { x: 0.0, y: 100.0, w: thick, h: 36.0 } } else { RectF { x: 100.0, y: 0.0, w: 36.0, h: thick } };
                let (hl, icon) = (highlight_rect(cell, side, 1.0), centred(cell, ICON));
                let mid = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
                assert_eq!((hl.w, mid(hl)), (hl.h, mid(icon)), "{thick} {side:?}");
                assert!(hl.w >= ICON + 4.0);
                let button = app_highlight(cell, side, 1.0);
                let pill = pill_rect(button, side, true);
                let apart = pill.x + pill.w <= icon.x || icon.x + icon.w <= pill.x || pill.y + pill.h <= icon.y || icon.y + icon.h <= pill.y;
                assert!(apart, "{thick} {side:?}: {pill:?} {icon:?}");
                assert!(pill.x >= cell.x && pill.y >= cell.y && pill.x + pill.w <= cell.x + cell.w && pill.y + pill.h <= cell.y + cell.h);
            }
        }
        // Narrow tray cells keep a gap between neighbours.
        assert_eq!(highlight_rect(RectF { x: 0.0, y: 0.0, w: 40.0, h: 30.0 }, Side::Left, 1.0).w, 26.0);
    }

    #[test]
    fn the_glass_and_indicator_stay_level_while_the_icon_rises() {
        let icons = 1.3;
        let w = button_width(icons, 12.0);
        let rest = layout_dock(56.0, 1000.0, false, Contents { no_start: true, tasks: 9, ..Contents::default() }, w);
        let r = rest.tasks[4];
        let at = r.x + r.w / 2.0;
        let plate = app_highlight(r, Side::Bottom, icons);
        for growth in [0.10, 0.55, 1.0] {
            for strength in [0.0, 0.5, 1.0] {
                let lens = Lens { growth, strength, ..Lens::full(at) };
                let mut parts = rest.clone();
                magnify(&mut parts, Side::Bottom, icons, lens);
                let cell = parts.tasks[4];
                let zoom = icon_zoom(cell, Side::Bottom, icons, lens);
                let hl = resting_highlight(cell, Side::Bottom, icons, zoom);
                assert!((hl.y - plate.y).abs() < 0.001 && (hl.h - plate.h).abs() < 0.001);
                assert_eq!(rest.len, parts.len);
                if strength == 1.0 {
                    assert!((zoom / icons - 1.0 - growth).abs() < 0.001);
                    let icon = centred(cell, ICON * zoom);
                    assert!(icon.y < centred(r, ICON * icons).y);
                    assert!(icon.y + icon.h < pill_rect(hl, Side::Bottom, true).y);
                    if growth >= 0.55 {
                        assert!(icon.y < 0.0);
                        assert_eq!(hit_at(&hits_of(&parts), at, icon.y + 1.0), Some(BarHit::Task(4)));
                    }
                }
            }
        }
    }

    #[test]
    fn the_highlight_stays_with_the_returning_icon_until_it_settles() {
        let p = layout_dock(66.0, 900.0, false, Contents { tasks: 3, clock: true, ..Contents::default() }, 52.0);
        let hits = hits_of(&p);
        let lens = Lens::full(p.tasks[1].x + 26.0);
        assert_eq!(wave_target(&hits, Side::Bottom, lens), Some(BarHit::Task(1)));
        let leaving = Lens { on: false, strength: 0.4, ..lens };
        assert_eq!(wave_target(&hits, Side::Bottom, leaving), Some(BarHit::Task(1)));
        assert_eq!(wave_target(&hits, Side::Bottom, Lens { strength: 0.0, ..leaving }), None);
        assert_eq!(wave_target(&hits, Side::Bottom, Lens::full(p.clock.unwrap().x + 10.0)), None);
    }

    #[test]
    fn raised_highlights_follow_icons_and_stay_inside_the_window_region() {
        let icons = 2.2;
        for side in [Side::Top, Side::Bottom, Side::Right, Side::Left] {
            for gap in [4.0, 8.0, 12.0, 32.0] {
                let w = button_width(icons, gap);
                let mut previous = 0.0;
                for strength in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let lens = Lens { gap, strength, growth: 0.65, ..Lens::full(DOCK_PAD + 4.5 * w) };
                    let mut p = layout_dock(66.0, 1600.0, side.is_vertical(), Contents { no_start: true, tasks: 9, ..Contents::default() }, w);
                    magnify(&mut p, side, icons, lens);
                    let cell = p.tasks[4];
                    let zoom = icon_zoom(cell, side, icons, lens);
                    let plate = raised_highlight(cell, side, zoom);
                    let icon = centred(cell, ICON * zoom);
                    let ext = icon_extension(cell, side, zoom, true, true);
                    assert!(plate.w >= previous && plate.w > icon.w);
                    assert!((plate.x + plate.w / 2.0 - icon.x - icon.w / 2.0).abs() < 0.001);
                    assert!((plate.y + plate.h / 2.0 - icon.y - icon.h / 2.0).abs() < 0.001);
                    assert!(ext.contains(plate.x, plate.y) && ext.contains(plate.x + plate.w, plate.y + plate.h));
                    previous = plate.w;
                }
            }
        }
    }

    #[test]
    fn unread_counts_scale_with_icons_and_stay_inside_tight_buttons() {
        assert_eq!(badge_height(2.2), 22.0);
        for icons in [1.0, 1.3, 1.8, 2.2, 2.5] {
            for gap in [4.0, 8.0, 32.0] {
                let cell = RectF { x: 5.0, y: 8.0, w: button_width(icons, gap), h: dock_thickness(32.0, icons) + rest_swell() };
                for scale in [1.0, 1.25, 1.5, 2.0] {
                    let icon = icon_slot(cell, icons, scale);
                    for width in [8.0, 19.0, 33.0] {
                        let r = badge_rect(cell, icon, badge_height(icons), width);
                        assert!(r.x >= cell.x && r.x + r.w <= cell.x + cell.w);
                        assert!(r.y >= cell.y && r.y + r.h < cell.y + cell.h);
                        assert!(r.w >= r.h);
                    }
                }
            }
        }
    }

    #[test]
    fn compact_spacing_keeps_magnified_neighbours_separate() {
        for icons in [1.0, 1.8, 2.5] {
            for gap in [4.0, 8.0, 12.0, 32.0] {
                let w = button_width(icons, gap);
                let row = layout_dock(64.0, 1920.0, false, Contents { no_start: true, tasks: 18, clock: true, ..Contents::default() }, w);
                assert!((row.tasks[1].x - row.tasks[0].x - ICON * icons - gap).abs() < 0.001);
                for n in 0..=72 {
                    let mut p = row.clone();
                    let lens = Lens { gap, growth: 1.0, ..Lens::full(DOCK_PAD + w * n as f32 / 4.0) };
                    magnify(&mut p, Side::Bottom, icons, lens);
                    assert_eq!(row.clock, p.clock);
                    for cell in p.tasks {
                        let k = icon_zoom(cell, Side::Bottom, icons, lens);
                        assert!(cell.w >= ICON * k + WAVE_GAP - 0.001, "{cell:?}, {icons}, {gap}, {n}");
                    }
                }
            }
        }
    }

    #[test]
    fn larger_icons_fit_in_the_dock_and_their_highlight() {
        assert_eq!(dock_thickness(32.0, 1.0), 32.0);
        assert_eq!(dock_thickness(48.0, 2.5), 54.0);
        for icons in [1.0, 1.3, 1.5, 2.0, 2.5] {
            let thick = dock_thickness(32.0, icons) + rest_swell();
            let button = button_width(icons, 12.0);
            for side in [Side::Bottom, Side::Left, Side::Top, Side::Right] {
                let vertical = side.is_vertical();
                let rest = layout_dock(thick, 1600.0, vertical, Contents { tasks: 10, ..Contents::default() }, button);
                for (growth, n) in [0.1, 0.55, 1.0].into_iter().flat_map(|g| (0..=44).map(move |n| (g, n))) {
                    let lens = Lens { growth, ..Lens::full(DOCK_PAD + button * n as f32 / 4.0) };
                    let mut parts = rest.clone();
                    magnify(&mut parts, side, icons, lens);
                    let mut end = DOCK_PAD;
                    for cell in std::iter::once(parts.start).chain(parts.tasks) {
                        let k = icon_zoom(cell, side, icons, lens);
                        let hl = resting_highlight(cell, side, icons, k);
                        let (at, along, across) = if vertical { (cell.y, cell.h, cell.w) } else { (cell.x, cell.w, cell.h) };
                        assert!((at - end).abs() < 0.001);
                        end = at + along;
                        assert!(along >= ICON * k + WAVE_GAP - 0.001);
                        assert!(across <= thick + lift(icons) + 0.001);
                        assert!(hl.x >= cell.x && hl.y >= cell.y && hl.x + hl.w <= cell.x + cell.w && hl.y + hl.h <= cell.y + cell.h);
                    }
                    assert!((end + DOCK_PAD - rest.len).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn large_icons_leave_room_for_the_clock_and_overflow() {
        let contents = Contents { tasks: 21, search: true, clock: true, lang: true, mic: true, net: true, sound: true, quick: true, desktop: true, ..Contents::default() };
        for (width, scale) in [(2560.0, 1.25), (3840.0, 1.5), (3840.0, 2.0)] {
            let span = width / scale;
            let parts = layout_dock(78.0, span, false, contents, button_width(2.5, 26.0));
            assert!(parts.len <= span);
            assert_eq!(parts.more.is_some(), parts.tasks.len() < contents.tasks);
            assert_eq!(parts.more.is_some(), span < 2000.0);
            let last = parts.more.unwrap_or(*parts.tasks.last().unwrap());
            assert!(last.x + last.w <= parts.divider.x);
            assert!(parts.clock.unwrap().x > parts.divider.x);
        }
    }

    #[test]
    fn the_speed_sits_in_the_middle_of_its_cell_with_even_sides() {
        use super::super::layout::{SPEED_LEN, TRAY_W};
        let cell = RectF { x: 200.0, y: 0.0, w: TRAY_W + SPEED_LEN, h: 48.0 };
        // "↓ 2K", "↓ 640K", "↓ 99.9M".
        for text_w in [22.0, 32.0, SPEED_TEXT_MAX] {
            let (icon, text) = speed_spots(cell, true, text_w, 1.0);
            let (before, after) = (icon.x - cell.x, cell.x + cell.w - text - text_w);
            assert!((before - after).abs() < 0.01, "{text_w}: {before} {after}");
            assert!(before >= WIDE_INSET + 4.0, "{text_w}: room inside the highlight, {before}");
            assert_eq!(text - (icon.x + icon.w), SPEED_GAP);
        }
        // Without the icon the lines alone sit in the middle.
        use super::super::layout::SPEED_ALONE_LEN;
        let cell = RectF { w: SPEED_ALONE_LEN, ..cell };
        for text_w in [22.0, SPEED_TEXT_MAX] {
            let (_, text) = speed_spots(cell, false, text_w, 1.0);
            let (before, after) = (text - cell.x, cell.x + cell.w - text - text_w);
            assert!((before - after).abs() < 0.01 && before >= WIDE_INSET + 3.0, "{text_w}: {before} {after}");
        }
    }

    #[test]
    fn the_battery_sits_in_the_middle_of_its_highlight() {
        for thick in [32.0, 36.0, 48.0, 72.0] {
            let swollen = thick + rest_swell();
            let cell = RectF { x: 100.0, y: 0.0, w: super::super::layout::BATTERY_LEN, h: swollen };
            let hl = tray_highlight(cell, Side::Bottom, 1.0);
            // As tall as the arrow's and the microphone's, at the same height.
            let next = tray_highlight(RectF { w: TRAY_W, ..cell }, Side::Bottom, 1.0);
            assert_eq!((hl.y, hl.h), (next.y, next.h), "{thick}");
            // "7%", "78%", "100%".
            for text_w in [17.0, 24.0, 31.0] {
                let (icon, text) = battery_spots(cell, text_w, 1.0);
                let (before, after) = (icon.x - hl.x, hl.x + hl.w - text - text_w);
                assert!((before - after).abs() < 0.01 && before >= 3.0, "{thick} {text_w}: {before} {after}");
            }
        }
        // A vertical tray keeps the same inset from the two sides.
        let cell = RectF { x: 0.0, y: 100.0, w: 46.0, h: 40.0 };
        assert_eq!(tray_highlight(cell, Side::Left, 1.0), RectF { x: 4.0, y: 103.0, w: 38.0, h: 34.0 });
    }

    #[test]
    fn the_running_pill_faces_the_screen_edge_and_grows_when_active() {
        let cell = RectF { x: 0.0, y: 100.0, w: 42.0, h: 56.0 };
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            let hl = app_highlight(cell, side, 1.3);
            for active in [true, false] {
                let pill = pill_rect(hl, side, active);
                assert_eq!(pill.w.max(pill.h), if active { PILL_ACTIVE } else { PILL_RUNNING });
                match side {
                    Side::Left => assert_eq!(pill.x, hl.x),
                    Side::Right => assert_eq!(pill.x + pill.w, hl.x + hl.w),
                    Side::Bottom => assert_eq!(pill.y + pill.h, hl.y + hl.h),
                    Side::Top => assert_eq!(pill.y, hl.y),
                }
            }
        }
    }

    #[test]
    fn resting_icons_land_on_whole_pixels_at_fractional_scales() {
        let cell = RectF { x: 35.5, y: 0.0, w: 42.0, h: 56.0 };
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let r = icon_slot(cell, 1.3, scale);
            for v in [r.x, r.y, r.w, r.h] {
                assert!((v * scale - (v * scale).round()).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn a_cell_maps_to_screen_pixels_from_the_window_corner() {
        let win = RectI { left: 10, top: 447, right: 70, bottom: 633 };
        let cell = RectF { x: 0.0, y: 50.0, w: 48.0, h: 44.0 };
        assert_eq!(cell_on_screen(win, cell, 1.25), RectI { left: 10, top: 510, right: 70, bottom: 565 });
    }

    #[test]
    fn a_late_animation_cannot_hide_a_dock_that_has_reopened() {
        assert!(!matches_completion(false, 1, 1));
        assert!(!matches_completion(true, 2, 1));
        assert!(!matches_completion(true, 2, 0));
        assert!(matches_completion(true, 2, 2));
        assert!(matches_completion(false, 2, 0));
    }

    #[test]
    fn entering_and_leaving_the_dock_never_moves_its_glass() {
        for side in [Side::Bottom, Side::Top, Side::Left, Side::Right] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let monitor = RectI { left: -2560, top: 0, right: 0, bottom: 1440 };
                let area = geometry::reserve_rect(monitor, scale, 66.0, 6.0, side);
                let dock = geometry::dock_rect(area, scale, 66.0, 6.0, 600.0, side);
                let window = dock_window(dock, side, 2.2, scale);
                let base = region_in(dock, window);
                assert_eq!((base.left + window.left, base.top + window.top), (dock.left, dock.top));
                assert_eq!((base.width(), base.height()), (dock.width(), dock.height()));
                for growth in [0.0, 0.65, 1.0, 0.65, 0.0] {
                    let needed = geometry::dock_rect(area, scale, 66.0 + lift(2.2) * growth, 6.0, 600.0, side);
                    assert!(contains(window, needed));
                }
            }
        }
    }

    #[test]
    fn a_dock_gone_down_stays_in_its_window_while_out() {
        let window = RectI { left: 700, top: 1010, right: 1220, bottom: 1070 };
        let rest = RectI { left: 760, top: 1016, right: 1160, bottom: 1070 };
        assert!(settles_in(window, rest, Place::Out), "no window move: no jump");
        assert!(!settles_in(rest, window, Place::Out), "bigger: the window must grow");
        assert!(!settles_in(window, rest, Place::Tucked) && !settles_in(window, rest, Place::Gone));
        assert_eq!(region_in(rest, window), RectI { left: 60, top: 6, right: 460, bottom: 60 });
    }

    #[test]
    fn growing_and_shrinking_tell_apart() {
        let big = RectI { left: 700, top: 1010, right: 1220, bottom: 1070 };
        let small = RectI { left: 760, top: 1010, right: 1160, bottom: 1070 };
        assert!(contains(big, small) && !contains(small, big) && contains(big, big));
        assert_eq!(offset_in(small, big), Vector2 { x: 60.0, y: 0.0 });
    }

    const THICK: f32 = 48.0;

    /// The dock with made-up apps, at the bottom of `h` DIP.
    fn picture(name: &str, h: f32, lens: impl Fn(f32) -> Lens) {
        use crate::ui::painter::shot;
        let app = |p: &mut Painter, glyph, c, (running, active), badge: Option<&str>| TaskCell {
            icon: Some(shot::app_icon(p, 40, glyph, c)),
            large: Some(shot::app_icon(p, 80, glyph, c)),
            badge: badge.map(|n| Badge::Count(n.into())),
            running,
            active,
            flashing: false,
        };
        let contents = Contents {
            search: true, tasks: 8, chevron: true, mic: true, lang: true, net: true,
            net_speed: true, battery: true, clock: true, desktop: true, ..Contents::default()
        };
        let w = layout_dock(THICK, 1200.0, false, contents, BUTTON_W).len.ceil();
        let lens = lens(w);
        let thick = THICK;
        let mut parts = layout_dock(thick, 1200.0, false, contents, BUTTON_W).moved(0.0, h - thick);
        magnify(&mut parts, Side::Bottom, 1.0, lens);
        shot::clear(name, w as u32, h as u32, |p| {
            let tasks = vec![
                app(p, '\u{E8B7}', Rgba(0xEA, 0xB3, 0x08, 0xFF), (true, false), None),
                app(p, '\u{E774}', Rgba(0x3B, 0x82, 0xF6, 0xFF), (true, true), None),
                app(p, '\u{E715}', Rgba(0x0E, 0xA5, 0xA5, 0xFF), (true, false), Some("3")),
                app(p, '\u{E8D6}', Rgba(0xF9, 0x73, 0x55, 0xFF), (true, false), None),
                app(p, '\u{E91B}', Rgba(0xA8, 0x55, 0xF7, 0xFF), (false, false), None),
                app(p, '\u{E70B}', Rgba(0x64, 0x74, 0x8B, 0xFF), (false, false), None),
                app(p, '\u{E756}', Rgba(0x22, 0x2A, 0x3A, 0xFF), (true, false), None),
                app(p, '\u{E7FC}', Rgba(0x22, 0xC5, 0x5E, 0xFF), (false, false), None),
            ];
            let theme = Theme::default();
            let scene = BarScene {
                clock: Some(super::super::clock::clock_text()),
                accent: theme.accent,
                hover: None,
                search: true,
                mic: Some(Mic { muted: false, in_use: false }),
                lang: Some(super::super::lang::LangLabel { lang: "ENG".into(), region: "IN".into() }),
                start_logo: StartLogo::Accent,
                start: true,
                battery: Some((84, false)),
                net: Some(Net::Wifi(Some(3))),
                net_rates: Some((250.0, 125.0)),
                sound: Some(Sound::of(0.5, false)),
                quick: false,
                tasks,
                tray: Vec::new(),
                chevron: Some(false),
                desktop: true,
                desktop_line: true,
            };
            let look = Look { theme: &theme, side: Side::Bottom, lens, hair: 0.5, icons: 1.0, hover_radius: 4.0, status: 1.0, zoom_enabled: true, hovered: None, radius: DOCK_RADIUS };
            paint(p, &parts, RectF { x: 0.0, y: h - thick, w, h: thick }, &scene, &look);
        });
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_dock() {
        picture("dock", THICK, |_| Lens::default());
    }

    #[test]
    #[ignore = "offscreen dock comparison at 150%"]
    fn picture_dock_wave() {
        use crate::ui::painter::shot;
        let theme = Theme { text: Rgba(22, 24, 29, 255), subtext: Rgba(108, 110, 113, 255), ..Theme::default() };
        let accent = Rgba(22, 122, 142, 255);
        let scale = 1.5;
        let icons = 2.2;
        let w = button_width(icons, 8.0);
        let pixels = shot::drawn(&shot::device(), (810, 360), scale, (0, 0), Rgba(206, 219, 234, 255), |p| {
            let mut apps: Vec<_> = (0..9).map(|i| {
                let colour = [Rgba(42, 136, 228, 255), Rgba(45, 54, 67, 255), Rgba(226, 103, 55, 255), Rgba(32, 146, 117, 255)][i % 4];
                let glyph = ['\u{E8B7}', '\u{E774}', '\u{E715}', '\u{E8D6}'][i % 4];
                TaskCell {
                    icon: Some(shot::app_icon(p, 66, glyph, colour)), large: Some(shot::app_icon(p, 109, glyph, colour)),
                    running: i % 3 != 0, active: i == 2, badge: None, flashing: false,
                }
            }).collect();
            let full = Lens { gap: 8.0, growth: 0.65, ..Lens::full(30.0 + DOCK_PAD + 4.5 * w) };
            for (offset, lens) in [(24.0, Lens::default()), (154.0, full)] {
                apps[1].flashing = true;
                apps[5].badge = Some(Badge::Dot);
                let style = crate::config::BadgeStyle::Count;
                for (index, count) in [(2, 1), (4, 24), (7, 132)] {
                    apps[index].badge = super::super::badges::badge(count, style);
                }
                p.round_rect(RectF { x: 30.0, y: offset, w: 480.0, h: 76.0 }, 12.0, Rgba(245, 246, 249, 255));
                let mut parts = layout_dock(76.0, 516.0, false, Contents { no_start: true, tasks: 9, ..Contents::default() }, w).moved(30.0, offset);
                magnify(&mut parts, Side::Bottom, icons, lens);
                let look = Look { theme: &theme, side: Side::Bottom, lens, hair: 1.0 / scale, icons, hover_radius: 4.0, status: 1.0, zoom_enabled: true, hovered: wave_target(&hits_of(&parts), Side::Bottom, lens), radius: DOCK_RADIUS };
                for (i, (cell, app)) in parts.tasks.into_iter().zip(&apps).enumerate() {
                    task(p, cell, i, app, accent, &look);
                }
            }
        });
        if let Some(dir) = std::env::var_os("NP_SHOTS") {
            std::fs::write(std::path::Path::new(&dir).join("dock-wave-810x360.raw"), pixels).unwrap();
        }
    }

    /// The pointer going along the dock: from 0.08 to 0.68 of it.
    #[test]
    #[ignore = "for scripts/film.py"]
    fn film_dock() {
        const FRAMES: u32 = 44;
        for i in 0..FRAMES {
            let strength = (i.min(FRAMES - 1 - i) as f32 / 4.0).min(1.0);
            picture(&format!("film-dock-{i:03}"), THICK + 10.0, |w| Lens { gap: 16.0, growth: 0.55, at: w * (0.08 + 0.6 * i as f32 / (FRAMES - 1) as f32), strength, on: true });
        }
    }
}
