//! The size of the first window. `preventOverflow` in tauri.conf.json isn't enough on Windows: on a small or
//! strongly scaled screen the window still opened larger than the screen, with its bottom under the taskbar.

/// A window's size with its frame, and its place, in physical pixels.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Place { x: i32, y: i32, width: u32, height: u32 }

/// Where the window should go to be in view, in the middle; None if it already is in view. `work` is the screen
/// without the taskbar.
fn fitted(window: Place, work: Place) -> Option<Place> {
    let inside = |at: i32, size: u32, from: i32, space: u32| at >= from && i64::from(at) + i64::from(size) <= i64::from(from) + i64::from(space);
    if inside(window.x, window.width, work.x, work.width) && inside(window.y, window.height, work.y, work.height) { return None }
    let (width, height) = (window.width.min(work.width), window.height.min(work.height));
    Some(Place { x: work.x + ((work.width - width) / 2) as i32, y: work.y + ((work.height - height) / 2) as i32, width, height })
}

/// Makes the window fit its screen. For while it's still hidden: nobody sees it change.
#[cfg(windows)]
pub fn fit(window: &tauri::WebviewWindow) {
    use tauri::{PhysicalPosition, PhysicalSize};
    let (Ok(Some(monitor)), Ok(at), Ok(outer), Ok(inner)) = (window.current_monitor(), window.outer_position(), window.outer_size(), window.inner_size()) else { return };
    let area = monitor.work_area();
    let work = Place { x: area.position.x, y: area.position.y, width: area.size.width, height: area.size.height };
    let Some(place) = fitted(Place { x: at.x, y: at.y, width: outer.width, height: outer.height }, work) else { return };
    // The size is set without the frame around it.
    let _ = window.set_size(PhysicalSize::new(place.width.saturating_sub(outer.width.saturating_sub(inner.width)), place.height.saturating_sub(outer.height.saturating_sub(inner.height))));
    let _ = window.set_position(PhysicalPosition::new(place.x, place.y));
}

#[cfg(test)]
mod tests {
    use super::{fitted, Place};
    const fn place(x: i32, y: i32, width: u32, height: u32) -> Place { Place { x, y, width, height } }

    #[test]
    fn a_window_larger_than_the_screen_is_made_to_fit_above_the_taskbar() {
        // As measured in the Windows Sandbox: 200%, with a 96 pixel taskbar.
        assert_eq!(fitted(place(0, 0, 2500, 1616), place(0, 0, 2470, 1490)), Some(place(0, 0, 2470, 1490)));
        // Only too high; the taskbar is at the top of a second screen on the left.
        assert_eq!(fitted(place(-1700, 0, 1440, 1100), place(-1920, 40, 1920, 1040)), Some(place(-1680, 40, 1440, 1040)));
    }

    #[test]
    fn a_window_in_view_stays_as_it_is() {
        assert_eq!(fitted(place(240, 70, 1440, 900), place(0, 0, 1920, 1040)), None);
        assert_eq!(fitted(place(0, 0, 1920, 1040), place(0, 0, 1920, 1040)), None);
    }

    #[test]
    fn a_window_that_fits_but_hangs_over_an_edge_is_brought_into_view() {
        assert_eq!(fitted(place(900, 300, 1440, 900), place(0, 0, 1920, 1040)), Some(place(240, 70, 1440, 900)));
    }
}
