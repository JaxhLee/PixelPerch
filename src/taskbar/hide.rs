//! Tucking the dock away: into its edge while a maximised window (or one
//! snapped under it) has the screen, and altogether for a fullscreen app.
//! Pushing the pointer against the edge brings a tucked dock back; it goes
//! again once the pointer has left it.
//!
//! Window events drive it. The only timer runs while a dock is out over a
//! window, to notice the pointer leaving.

use crate::config::BarHide;
use crate::layout::RectI;
use crate::monitors::{is_desktop, is_fullscreen};

use super::geometry::Side;

/// What has a dock's screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Cover {
    /// Nothing that minds the dock.
    #[default]
    Clear,
    /// A window wants the dock's space.
    Window,
    /// A fullscreen app or game.
    Fullscreen,
}

/// Where the dock is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Place {
    #[default]
    Out,
    /// Inside its edge, listening for the pointer there.
    Tucked,
    /// Not on screen at all.
    Gone,
}

/// A window on the dock's screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub rect: RectI,
    pub maximised: bool,
    /// Snapped to a side or corner.
    pub snapped: bool,
    /// Has a resizable border or a title bar, even one it draws itself.
    pub framed: bool,
    pub class: String,
}

/// What covers a screen showing `windows` (front one first) whose dock
/// lies on `dock`; `game` when Windows says a Direct3D game holds the
/// screen exclusively.
pub fn cover_of(windows: &[Seen], screen: RectI, dock: RectI, mode: BarHide, game: bool) -> Cover {
    // A maximised window only wants room, even one that is exactly the
    // screen (apps drawing their own title bar are, over a tucked dock);
    // one with no frame at all that is exactly the screen is a borderless
    // game, and so is any that covers it while Windows says a game has it.
    let fills = |w: &Seen| is_fullscreen(w.rect, screen, &w.class) && (!w.maximised || (!w.framed && w.rect == screen) || game);
    // What is behind the desktop can't be seen.
    let windows = windows.split(|w| is_desktop(&w.class)).next().unwrap_or_default();
    if windows.first().is_some_and(fills) {
        return Cover::Fullscreen;
    }
    let touches = |r: RectI| r.left < dock.right && r.right > dock.left && r.top < dock.bottom && r.bottom > dock.top;
    let wants_room = |w: &Seen| w.maximised || fills(w) || (w.snapped && touches(w.rect));
    match mode {
        BarHide::Always => Cover::Window,
        BarHide::Maximized if windows.iter().any(wants_room) => Cover::Window,
        BarHide::Maximized | BarHide::Off => Cover::Clear,
    }
}

/// One dock's hiding.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Hiding {
    cover: Cover,
    /// Brought out over the window by the pointer.
    called: bool,
    /// First unoccupied instant, in monotonic milliseconds.
    away_since: Option<u64>,
    flash_until: Option<u64>,
    /// Start or Search is open: the dock is out with it, as Windows' own
    /// taskbar is, even over a game.
    panel: bool,
}

impl Hiding {
    pub fn place(&self) -> Place {
        if self.panel {
            return Place::Out;
        }
        match self.cover {
            Cover::Clear => Place::Out,
            Cover::Window if self.called => Place::Out,
            Cover::Window => Place::Tucked,
            Cover::Fullscreen => Place::Gone,
        }
    }

    /// Whether the dock is out over a window, and so must notice the
    /// pointer leaving.
    pub fn watching(&self) -> bool {
        self.cover == Cover::Window && self.called && !self.panel
    }

    /// The windows changed. A dock in use (`busy`: the pointer is on it, or
    /// a menu of it is open) isn't pulled away from under the pointer.
    pub fn set_cover(self, cover: Cover, busy: bool) -> Hiding {
        if cover == self.cover {
            return self;
        }
        Hiding { cover, called: cover == Cover::Window && busy, away_since: None, flash_until: None, ..self }
    }

    /// Start or Search opened or closed. Closing it with the pointer on the
    /// dock (`busy`) leaves the dock out over a window until the pointer goes.
    pub fn set_panel(self, open: bool, busy: bool) -> Hiding {
        if open == self.panel {
            return self;
        }
        let called = if open { self.called } else { self.cover == Cover::Window && busy };
        Hiding { panel: open, called, away_since: None, flash_until: None, ..self }
    }

    /// The pointer pushed against the edge.
    pub fn call(self) -> Hiding {
        Hiding { called: self.cover == Cover::Window, away_since: None, ..self }
    }

    pub fn cancel_hide(&mut self) {
        self.away_since = None;
    }

    pub fn flash(self, now: u64) -> Hiding {
        if self.place() != Place::Tucked { return self; }
        Hiding { flash_until: Some(now.saturating_add(5000)), ..self.call() }
    }

    /// A timer already queued when the pointer came back must not hide
    /// the dock early. Measure elapsed time from the most recent exit.
    pub fn look(mut self, busy: bool, now: u64, delay: u32) -> (Self, Option<u32>) {
        if let Some(until) = self.flash_until {
            if !busy && now < until {
                return (self, Some((until - now).min(250) as u32));
            }
            self.flash_until = None;
        }
        if !self.watching() || busy {
            self.cancel_hide();
            return (self, None);
        }
        let since = *self.away_since.get_or_insert(now);
        let left = u64::from(delay).saturating_sub(now.saturating_sub(since));
        if left == 0 {
            self.called = false;
            self.cancel_hide();
            return (self, None);
        }
        (self, Some(left as u32))
    }
}

/// Once open, keep the dock out across the entire gap to its calling
/// edge. Use actual screen pixels, including rounding at fractional DPI.
/// This strip is only for pointer checks, never a window or a click target.
pub fn keep_open_strip(dock: RectI, screen: RectI, minimum: i32, side: Side) -> RectI {
    let gap = match side {
        Side::Bottom => screen.bottom - dock.bottom,
        Side::Top => dock.top - screen.top,
        Side::Left => dock.left - screen.left,
        Side::Right => screen.right - dock.right,
    };
    strip_rect(dock, screen, minimum.max(gap), side)
}

/// The strip of a tucked dock's window (physical px): `t` thick, against the
/// screen's edge. At the bottom it is the whole edge, as with Windows' own
/// taskbar; at the others it is only as long as the dock, as windows have
/// their close button and tabs in the corners there.
pub fn strip_rect(dock: RectI, screen: RectI, t: i32, side: Side) -> RectI {
    match side {
        Side::Left => RectI { left: screen.left, right: screen.left + t, ..dock },
        Side::Right => RectI { left: screen.right - t, right: screen.right, ..dock },
        Side::Top => RectI { top: screen.top, bottom: screen.top + t, ..dock },
        Side::Bottom => RectI { top: screen.bottom - t, ..screen },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RectI = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };
    const DOCK: RectI = RectI { left: 0, top: 310, right: 50, bottom: 770 };

    fn win(rect: RectI, maximised: bool, snapped: bool) -> Seen {
        Seen { rect, maximised, snapped, framed: true, class: "App".into() }
    }

    fn cover(windows: &[Seen], mode: BarHide) -> Cover {
        cover_of(windows, SCREEN, DOCK, mode, false)
    }

    #[test]
    fn a_game_windows_says_holds_the_screen_removes_the_dock_even_with_a_frame() {
        // Older games: maximised, with a frame, exactly the screen (#37).
        let game = win(SCREEN, true, false);
        assert_eq!(cover_of(&[game.clone()], SCREEN, DOCK, BarHide::Maximized, false), Cover::Window);
        assert_eq!(cover_of(&[game.clone()], SCREEN, DOCK, BarHide::Maximized, true), Cover::Fullscreen);
        assert_eq!(cover_of(&[game], SCREEN, DOCK, BarHide::Off, true), Cover::Fullscreen);
        // A game on another screen doesn't send this one's dock away.
        let small = win(RectI { left: 100, top: 100, right: 800, bottom: 600 }, false, false);
        assert_eq!(cover_of(&[small], SCREEN, DOCK, BarHide::Off, true), Cover::Clear);
    }

    #[test]
    fn a_maximised_window_covers_the_dock_even_behind_a_small_one() {
        // Maximised windows hang a few pixels over the screen.
        let max = win(RectI { left: -8, top: -8, right: 1928, bottom: 1088 }, true, false);
        let small = win(RectI { left: 400, top: 200, right: 900, bottom: 600 }, false, false);
        assert_eq!(cover(&[small.clone()], BarHide::Maximized), Cover::Clear);
        assert_eq!(cover(&[small, max.clone()], BarHide::Maximized), Cover::Window);
        assert_eq!(cover(&[max], BarHide::Off), Cover::Clear);
    }

    #[test]
    fn a_borderless_game_maximised_to_exactly_the_screen_removes_the_dock_in_every_mode() {
        // No frame at all: it is the whole screen, as a game is.
        let game = Seen { framed: false, ..win(SCREEN, true, false) };
        for mode in [BarHide::Off, BarHide::Maximized, BarHide::Always] {
            assert_eq!(cover(&[game.clone()], mode), Cover::Fullscreen, "{mode:?}");
        }
    }

    #[test]
    fn an_app_drawing_its_own_title_bar_maximised_over_a_tucked_dock_only_wants_room() {
        // VS Code and the like keep a resizable frame but hang nothing over
        // the edges: exactly the screen once the dock tucks. Counting that as
        // fullscreen sent the dock away and back, over and over.
        let code = win(SCREEN, true, false);
        assert_eq!(cover(&[code.clone()], BarHide::Maximized), Cover::Window);
        assert_eq!(cover(&[code], BarHide::Off), Cover::Clear);
    }

    #[test]
    fn a_window_snapped_over_the_dock_covers_it_and_one_beside_it_does_not() {
        let left = win(RectI { left: 0, top: 0, right: 960, bottom: 1080 }, false, true);
        let right = win(RectI { left: 960, top: 0, right: 1920, bottom: 1080 }, false, true);
        assert_eq!(cover(&[left], BarHide::Maximized), Cover::Window);
        assert_eq!(cover(&[right], BarHide::Maximized), Cover::Clear);
    }

    #[test]
    fn a_fullscreen_app_in_front_removes_the_dock_in_every_mode() {
        let full = win(SCREEN, false, false);
        let small = win(RectI { left: 400, top: 200, right: 900, bottom: 600 }, false, false);
        for mode in [BarHide::Off, BarHide::Maximized, BarHide::Always] {
            assert_eq!(cover(&[full.clone(), small.clone()], mode), Cover::Fullscreen);
        }
        // With another window in front of it, the person is using that one.
        assert_eq!(cover(&[small.clone(), full.clone()], BarHide::Off), Cover::Clear);
        assert_eq!(cover(&[small, full], BarHide::Maximized), Cover::Window);
    }

    #[test]
    fn always_covers_an_empty_screen() {
        assert_eq!(cover(&[], BarHide::Always), Cover::Window);
        assert_eq!(cover(&[], BarHide::Maximized), Cover::Clear);
    }

    #[test]
    fn a_covered_dock_tucks_comes_when_called_and_goes_once_left() {
        let h = Hiding::default();
        assert_eq!(h.place(), Place::Out);
        let h = h.set_cover(Cover::Window, false);
        assert_eq!((h.place(), h.watching()), (Place::Tucked, false));
        let h = h.call();
        assert_eq!((h.place(), h.watching()), (Place::Out, true));
        let (h, wait) = h.look(false, 100, 100);
        assert_eq!(wait, Some(100));
        let (h, _) = h.look(true, 170, 100);
        let (h, wait) = h.look(false, 180, 100);
        assert_eq!(wait, Some(100));
        let (h, wait) = h.look(false, 200, 100);
        assert_eq!(wait, Some(80));
        assert_eq!(h.place(), Place::Out);
        let (h, _) = h.look(false, 280, 100);
        assert_eq!((h.place(), h.watching()), (Place::Tucked, false));
        // The window goes: the dock is simply out.
        let h = h.call().set_cover(Cover::Clear, false);
        assert_eq!((h.place(), h.watching()), (Place::Out, false));
    }

    #[test]
    fn crossing_the_bottom_gap_never_hides_an_open_dock_even_at_zero_delay() {
        let out = Hiding::default().set_cover(Cover::Window, false).call();
        for (screen, gap) in [
            (RectI { left: -2560, top: 0, right: 0, bottom: 1440 }, 6),
            (RectI { left: 2560, top: -154, right: 6400, bottom: 2006 }, 9),
        ] {
            let dock = RectI { left: screen.left + 400, top: screen.bottom - gap - 99, right: screen.right - 400, bottom: screen.bottom - gap };
            let strip = keep_open_strip(dock, screen, 2, Side::Bottom);
            let called = strip_rect(dock, screen, 2, Side::Bottom);
            assert_eq!(called.height(), 2);
            assert!(!called.contains(dock.left, dock.bottom));
            for x in [screen.left, dock.left, dock.right, screen.right - 1] {
                for y in dock.bottom..screen.bottom {
                    assert_eq!(out.look(strip.contains(x, y), 100, 0).0.place(), Place::Out);
                }
            }
            for (x, y) in [(screen.left - 1, dock.bottom), (screen.right, dock.bottom), (dock.left, screen.bottom), (screen.left, dock.bottom - 1)] {
                assert_eq!(out.look(strip.contains(x, y), 100, 0).0.place(), Place::Tucked);
            }
        }
    }

    #[test]
    fn the_gap_respects_side_dock_ends_and_flush_docks_keep_their_edge() {
        let left = RectI { left: 8, right: 58, ..DOCK };
        let right = RectI { left: 1862, right: 1912, ..DOCK };
        let top = RectI { left: 500, top: 8, right: 1000, bottom: 58 };
        assert_eq!(keep_open_strip(left, SCREEN, 2, Side::Left), RectI { left: 0, right: 8, ..left });
        assert_eq!(keep_open_strip(right, SCREEN, 2, Side::Right), RectI { left: 1912, right: 1920, ..right });
        assert_eq!(keep_open_strip(top, SCREEN, 2, Side::Top), RectI { top: 0, bottom: 8, ..top });
        assert_eq!(keep_open_strip(DOCK, SCREEN, 2, Side::Left), strip_rect(DOCK, SCREEN, 2, Side::Left));
    }

    #[test]
    fn flashing_respects_fullscreen_and_the_configured_leave_delay() {
        let hidden = Hiding::default().set_cover(Cover::Window, false);
        let shown = hidden.flash(100);
        assert_eq!(shown.place(), Place::Out);
        assert_eq!(shown.look(false, 5099, 0).0.place(), Place::Out);
        assert_eq!(shown.look(false, 5100, 0).0.place(), Place::Tucked);
        assert_eq!(shown.look(false, 5100, 120).1, Some(120));
        let occupied = shown.look(true, 200, 0).0;
        assert_eq!(occupied.look(false, 220, 0).0.place(), Place::Tucked);
        assert_eq!(hidden.set_cover(Cover::Fullscreen, false).flash(300).place(), Place::Gone);
        assert_eq!(shown.set_cover(Cover::Fullscreen, false).set_cover(Cover::Window, false), hidden);
        assert_eq!(Hiding::default().flash(0), Hiding::default());
    }

    #[test]
    fn zero_delay_hides_on_leave_but_never_over_a_menu_or_preview() {
        let h = Hiding::default().set_cover(Cover::Window, true);
        assert_eq!(h.look(true, 100, 0), (h, None));
        assert_eq!(h.look(false, 100, 0).0.place(), Place::Tucked);
        for covered in [Hiding::default(), h.set_panel(true, true), h.set_cover(Cover::Fullscreen, false)] {
            assert_eq!(covered.look(false, 100, 0), (covered, None));
        }
    }

    #[test]
    fn a_long_deadline_is_cancelled_even_by_a_brief_return() {
        let h = Hiding::default().set_cover(Cover::Window, true);
        let (mut h, _) = h.look(false, 0, 2000);
        h.cancel_hide();
        let (h, _) = h.look(false, 1999, 2000);
        assert_eq!(h.look(false, 2000, 2000).1, Some(1999));
        assert_eq!(h.look(false, 3999, 2000).0.place(), Place::Tucked);
    }

    #[test]
    fn a_dock_in_use_stays_until_it_is_left_and_window_events_do_not_hurry_it() {
        let h = Hiding::default().set_cover(Cover::Window, true);
        assert_eq!((h.place(), h.watching()), (Place::Out, true));
        // The same window moving again changes nothing.
        assert_eq!(h.set_cover(Cover::Window, false), h);
    }

    #[test]
    fn nothing_behind_the_lifted_desktop_hides_the_dock() {
        let desktop = Seen { class: "WorkerW".into(), ..win(SCREEN, false, false) };
        let game = win(SCREEN, false, false);
        assert_eq!(cover(&[desktop.clone(), game.clone()], BarHide::Maximized), Cover::Clear);
        assert_eq!(cover(&[game, desktop], BarHide::Maximized), Cover::Fullscreen);
    }

    #[test]
    fn a_fullscreen_app_cannot_be_interrupted() {
        let h = Hiding::default().set_cover(Cover::Fullscreen, true);
        assert_eq!((h.place(), h.call().place()), (Place::Gone, Place::Gone));
        // Back to a maximised window: tucked, not out.
        assert_eq!(h.set_cover(Cover::Window, false).place(), Place::Tucked);
    }

    #[test]
    fn start_or_search_brings_the_dock_out_even_over_a_game() {
        for cover in [Cover::Window, Cover::Fullscreen] {
            let h = Hiding::default().set_cover(cover, false);
            assert_ne!(h.place(), Place::Out, "{cover:?}");
            let open = h.set_panel(true, false);
            assert_eq!(open.place(), Place::Out, "{cover:?}");
            // The windows changing under Start keep it out.
            assert_eq!(open.set_cover(Cover::Window, false).place(), Place::Out, "{cover:?}");
            // Closed with the pointer away: the dock goes back.
            assert_eq!(open.set_panel(false, false).place(), h.place(), "{cover:?}");
        }
    }

    #[test]
    fn closing_start_with_the_pointer_on_the_dock_keeps_it_out_over_a_window() {
        let h = Hiding::default().set_cover(Cover::Window, false).set_panel(true, false);
        let closed = h.set_panel(false, true);
        assert_eq!((closed.place(), closed.watching()), (Place::Out, true));
    }

    #[test]
    fn the_strip_lies_on_the_screen_edge_beside_the_dock() {
        assert_eq!(strip_rect(DOCK, SCREEN, 2, Side::Left), RectI { right: 2, ..DOCK });
        // An island dock floats off the edge; its strip doesn't.
        let right = RectI { left: 1860, top: 310, right: 1910, bottom: 770 };
        assert_eq!(strip_rect(right, SCREEN, 2, Side::Right), RectI { left: 1918, right: 1920, ..right });
        let bottom = RectI { left: 700, top: 1030, right: 1200, bottom: 1080 };
        assert_eq!(strip_rect(bottom, SCREEN, 2, Side::Bottom), RectI { top: 1078, ..SCREEN });
        let top = RectI { left: 700, top: 0, right: 1200, bottom: 50 };
        assert_eq!(strip_rect(top, SCREEN, 2, Side::Top), RectI { bottom: 2, ..top });
    }
}
