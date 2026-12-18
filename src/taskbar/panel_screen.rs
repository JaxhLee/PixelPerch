//! Choose the pointer's monitor once when a Windows shell panel opens.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};

use super::{Bar, BarHit, SEARCH_GAP_DIP, geometry, tuck, winwatch::{self, ShellPanel}};
use crate::{layout::RectI, monitors};

#[derive(Default)]
pub(super) struct Placement {
    open: Option<OpenPanel>,
}

struct OpenPanel {
    handle: isize,
    target: String,
    redirected: bool,
    attempts: u8,
    workspace_host: bool,
    start_attempts: u8,
}

fn workspace_host(kind: ShellPanel, panel: RectI, monitor: RectI) -> bool {
    kind == ShellPanel::Start && panel.width() >= monitor.width() * 9 / 10
        && panel.height() >= monitor.height() * 8 / 10
}

fn host_bounds(mut screen: RectI, area: RectI, side: geometry::Side) -> RectI {
    match side {
        geometry::Side::Bottom => screen.bottom = screen.bottom.min(area.top),
        geometry::Side::Top => screen.top = screen.top.max(area.bottom),
        geometry::Side::Left => screen.left = screen.left.max(area.right),
        geometry::Side::Right => screen.right = screen.right.min(area.left),
    }
    screen
}

fn destination(pointer: Option<String>, current: &str, available: impl FnOnce(&str) -> bool) -> String {
    pointer.filter(|id| available(id)).unwrap_or_else(|| current.to_owned())
}

fn quick_region(window: HWND) -> Option<RectI> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, GetRgnBox, GetWindowRgn};
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_invalid() { return None; }
        let mut bounds = RECT::default();
        let valid = GetWindowRgn(window, region).0 > 1 && GetRgnBox(region, &mut bounds).0 > 1;
        let _ = DeleteObject(region.into());
        valid.then_some(RectI { left: bounds.left, top: bounds.top, right: bounds.right, bottom: bounds.bottom })
    }
}

fn quick_bounds(panel: RectI, visible: Option<RectI>, button: RectI, screen: RectI, side: geometry::Side, gap: i32) -> RectI {
    let region = visible.filter(|rect| rect.width() > 0 && rect.height() > 0 && rect.left >= 0 && rect.top >= 0)
        .unwrap_or(RectI { left: 0, top: 0, right: panel.width(), bottom: panel.height() });
    let spot = geometry::beside(button, region.width(), region.height(), screen, gap, side);
    let left = spot.left - region.left;
    let top = if side == geometry::Side::Bottom {
        button.top - gap - region.bottom
    } else {
        spot.top - region.top
    };
    RectI { left, top, right: left + panel.width().max(region.right), bottom: top + panel.height().max(region.bottom) }
}

fn position(kind: ShellPanel, panel: RectI, screen: RectI, area: RectI, side: geometry::Side, gap: i32) -> (i32, i32) {
    let width = panel.width();
    let height = panel.height();
    let left = if kind == ShellPanel::Quick {
        screen.right - gap - width
    } else {
        screen.left + (screen.width() - width) / 2
    };
    let top = if side == geometry::Side::Top { screen.top + gap } else { screen.bottom - gap - height };
    let rect = RectI { left, top, right: left + width, bottom: top + height };
    let (horizontal, vertical) = geometry::clear_of(rect, area, side, gap).unwrap_or((left, top));
    (horizontal.clamp(screen.left, (screen.right - width).max(screen.left)),
     vertical.clamp(screen.top, (screen.bottom - height).max(screen.top)))
}

impl Placement {
    pub(super) fn place(&mut self, bars: &[Bar]) {
        let Some(handle) = winwatch::foreground() else { return };
        let window = HWND(handle as *mut _);
        let Some(kind) = winwatch::panel_for(window) else {
            self.open = None;
            return;
        };
        let Some(panel) = tuck::rect_of(window).filter(|rect| rect.width() > 0 && rect.height() > 0) else { return };
        let Some(source) = monitors::info_for(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }) else { return };
        let current = source.id;
        if self.open.as_ref().is_none_or(|state| state.handle != handle) {
            let id = destination(monitors::cursor_monitor().map(|monitor| monitor.id), &current, |id| {
                bars.iter().any(|bar| bar.monitor.id == id)
            });
            self.open = Some(OpenPanel { handle, target: id, redirected: false, attempts: 0, workspace_host: false, start_attempts: 0 });
        }
        let Some(open) = &mut self.open else { return };
        let Some(bar) = bars.iter().find(|bar| bar.monitor.id == open.target) else { return };
        if kind == ShellPanel::Search && open.start_attempts < 3
            && let Some(start) = winwatch::visible_start()
            && let Some(rect) = tuck::rect_of(start)
            && let Some(origin) = monitors::info_for(unsafe { MonitorFromWindow(start, MONITOR_DEFAULTTONEAREST) })
            && (origin.id != open.target || open.start_attempts > 0)
            && (workspace_host(ShellPanel::Start, rect, origin.rect) || open.start_attempts > 0)
        {
            let bounds = host_bounds(bar.monitor.rect, bar.area, bar.side);
            if bounds != rect && bounds.width() > 0 && bounds.height() > 0 {
                open.start_attempts += 1;
                winwatch::move_panel(start, ShellPanel::Start, (bounds.left, bounds.top), Some((bounds.width(), bounds.height())));
            }
        }
        if open.attempts >= 3 { return; }
        open.workspace_host |= workspace_host(kind, panel, source.rect);
        if open.workspace_host && (current != open.target || open.redirected) {
            let bounds = host_bounds(bar.monitor.rect, bar.area, bar.side);
            if panel != bounds && bounds.width() > 0 && bounds.height() > 0 {
                open.attempts += 1;
                open.redirected = true;
                winwatch::move_panel(window, kind, (bounds.left, bounds.top), Some((bounds.width(), bounds.height())));
            }
            return;
        }
        let gap = (SEARCH_GAP_DIP * bar.monitor.scale).round() as i32;
        if kind == ShellPanel::Quick && let Some(button) = bar.part_on_screen(BarHit::Quick) {
            let bounds = quick_bounds(panel, quick_region(window), button, bar.monitor.rect, bar.side, gap);
            if bounds != panel {
                open.attempts += 1;
                let resize = (bounds.width() != panel.width() || bounds.height() != panel.height())
                    .then_some((bounds.width(), bounds.height()));
                winwatch::move_panel(window, kind, (bounds.left, bounds.top), resize);
            }
            return;
        }
        let spot = if current != open.target || open.redirected {
            position(kind, panel, bar.monitor.rect, bar.area, bar.side, gap)
        } else if kind == ShellPanel::Search {
            let Some(spot) = geometry::clear_of(panel, bar.area, bar.side, gap) else { return };
            spot
        } else {
            return;
        };
        if spot != (panel.left, panel.top) {
            open.attempts += 1;
            open.redirected |= current != open.target;
            winwatch::move_panel(window, kind, spot, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_settings_sits_above_the_button_even_on_the_original_screen() {
        let screen = RectI { left: 0, top: 0, right: 2560, bottom: 1440 };
        let button = RectI { left: 1710, top: 1375, right: 1740, bottom: 1437 };
        let host = RectI { left: 2176, top: 0, right: 2560, bottom: 1392 };
        for height in [360, 1392] {
            let bounds = quick_bounds(RectI { bottom: height, ..host }, None, button, screen, geometry::Side::Bottom, 8);
            assert_eq!(bounds.left + bounds.right, button.left + button.right);
            assert_eq!(bounds.bottom, button.top - 8);
            assert_eq!(bounds.height(), height);
            assert_eq!(bounds, quick_bounds(bounds, None, button, screen, geometry::Side::Bottom, 8));
        }
    }

    #[test]
    fn quick_settings_stays_inside_a_scaled_monitor_near_the_edge() {
        let screen = RectI { left: 2560, top: -154, right: 6400, bottom: 2406 };
        let button = RectI { left: 6310, top: 2308, right: 6355, bottom: 2401 };
        let panel = RectI { left: 0, top: 0, right: 576, bottom: 540 };
        let bounds = quick_bounds(panel, None, button, screen, geometry::Side::Bottom, 12);
        assert_eq!((bounds.right, bounds.bottom), (6388, 2296));
        assert_eq!((bounds.width(), bounds.height()), (576, 540));
    }

    #[test]
    fn quick_settings_restores_the_full_shell_region_without_clipping() {
        let screen = RectI { left: 0, top: 0, right: 2560, bottom: 1440 };
        let button = RectI { left: 1692, top: 1375, right: 1722, bottom: 1437 };
        let previous = RectI { left: 1515, top: 8, right: 1899, bottom: 1367 };
        let region = RectI { left: 0, top: 1037, right: 384, bottom: 1392 };
        let place = |panel| quick_bounds(panel, Some(region), button, screen, geometry::Side::Bottom, 8);
        let restored = place(previous);
        assert_eq!(restored.height(), 1392);
        assert_eq!(restored.top + region.top, 1012);
        assert_eq!(restored.top + region.bottom, button.top - 8);
        assert_eq!(restored.left + region.width() / 2, 1707);
        assert_eq!(place(restored), restored);
    }

    #[test]
    fn start_workspace_spans_the_destination_above_the_dock() {
        let main = RectI { left: 0, top: 0, right: 2560, bottom: 1440 };
        let panel = RectI { bottom: 1392, ..main };
        let second = RectI { left: 2560, top: -154, right: 6400, bottom: 2006 };
        assert!(workspace_host(ShellPanel::Start, panel, main));
        assert!(!workspace_host(ShellPanel::Quick, panel, main));
        assert!(!workspace_host(ShellPanel::Start, RectI { right: 840, ..panel }, main));
        let target = host_bounds(second, RectI { top: 1904, ..second }, geometry::Side::Bottom);
        assert_eq!((target.left, target.top, target.width(), target.height()), (2560, -154, 3840, 2058));
    }

    #[test]
    fn pointer_selects_either_screen_regardless_of_the_shell_default() {
        let connected = |id: &str| matches!(id, "main" | "second");
        assert_eq!(destination(Some("second".into()), "main", connected), "second");
        assert_eq!(destination(Some("main".into()), "second", connected), "main");
        assert_eq!(destination(None, "second", connected), "second");
        assert_eq!(destination(Some("removed".into()), "main", connected), "main");
    }

    #[test]
    fn panels_stay_inside_the_target_screen_after_dpi_changes() {
        let screen = RectI { left: 2560, top: -154, right: 6400, bottom: 2006 };
        let area = RectI { top: 1898, ..screen };
        for (width, height) in [(840, 800), (1260, 1200)] {
            let panel = RectI { left: 0, top: 0, right: width, bottom: height };
            let spot = |kind| position(kind, panel, screen, area, geometry::Side::Bottom, 12);
            assert_eq!(spot(ShellPanel::Start), (4480 - width / 2, 1886 - height));
            assert_eq!(spot(ShellPanel::Quick), (6388 - width, 1886 - height));
        }
    }
}
