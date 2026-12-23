//! Thin overlay scrollbar geometry (L2): pure functions mapping
//! between scroll offsets and thumb position, unit-tested without
//! GPUI. The UI layer feeds viewport/content heights from a
//! `ScrollHandle` (`bounds().size.height`, `max_offset().y`,
//! `-offset().y`) and renders a 6px translucent thumb on a 12px
//! hover track, Obsidian-style.

/// Minimum thumb height so huge notes stay grabbable.
pub const MIN_THUMB: f32 = 24.0;
/// Padding kept at both ends of the track.
pub const TRACK_PAD: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    /// Top of the thumb within the track (px, includes TRACK_PAD).
    pub y: f32,
    pub height: f32,
}

/// Thumb geometry for a viewport of `viewport_h` showing content of
/// `content_h` scrolled by `scroll_top` (0..=content-viewport).
/// Returns None when everything fits (no scrollbar, Obsidian hides
/// it). `track_h` is the full track height (usually == viewport_h).
pub fn thumb_geometry(
    viewport_h: f32,
    content_h: f32,
    scroll_top: f32,
    track_h: f32,
) -> Option<Thumb> {
    if viewport_h <= 0. || track_h <= TRACK_PAD * 2. || content_h <= viewport_h + 0.5 {
        return None;
    }
    let usable = track_h - TRACK_PAD * 2.;
    let height = (usable * viewport_h / content_h).clamp(MIN_THUMB.min(usable), usable);
    let max_scroll = content_h - viewport_h;
    let frac = (scroll_top / max_scroll).clamp(0., 1.);
    let y = TRACK_PAD + frac * (usable - height);
    Some(Thumb { y, height })
}

/// Inverse of `thumb_geometry`: scroll_top for a thumb whose top is
/// at `thumb_y` within the track. Used while dragging (the caller
/// subtracts the grab offset inside the thumb first).
pub fn scroll_top_for_thumb_y(
    viewport_h: f32,
    content_h: f32,
    thumb_y: f32,
    track_h: f32,
) -> f32 {
    let max_scroll = (content_h - viewport_h).max(0.);
    if max_scroll == 0. || track_h <= TRACK_PAD * 2. {
        return 0.;
    }
    let usable = track_h - TRACK_PAD * 2.;
    let height = (usable * viewport_h / content_h).clamp(MIN_THUMB.min(usable), usable);
    let travel = (usable - height).max(0.);
    if travel == 0. {
        return 0.;
    }
    let frac = ((thumb_y - TRACK_PAD) / travel).clamp(0., 1.);
    frac * max_scroll
}

/// Track click paging: clicking above/below the thumb pages by
/// ~90% of the viewport toward the click; clicking the thumb itself
/// returns None (that starts a drag instead).
pub fn page_scroll_top(
    viewport_h: f32,
    content_h: f32,
    scroll_top: f32,
    track_h: f32,
    click_y: f32,
) -> Option<f32> {
    let thumb = thumb_geometry(viewport_h, content_h, scroll_top, track_h)?;
    if click_y >= thumb.y && click_y <= thumb.y + thumb.height {
        return None;
    }
    let page = viewport_h * 0.9;
    let max_scroll = (content_h - viewport_h).max(0.);
    let target = if click_y < thumb.y {
        scroll_top - page
    } else {
        scroll_top + page
    };
    Some(target.clamp(0., max_scroll))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.01, "{a} vs {b}");
    }

    #[test]
    fn no_scrollbar_when_content_fits() {
        assert_eq!(thumb_geometry(600., 600., 0., 600.), None);
        assert_eq!(thumb_geometry(600., 400., 0., 600.), None);
        assert_eq!(thumb_geometry(0., 1000., 0., 600.), None);
    }

    #[test]
    fn thumb_size_and_position() {
        // Half the content visible: thumb is half the usable track.
        let t = thumb_geometry(500., 1000., 0., 500.).unwrap();
        close(t.height, 248.);
        close(t.y, TRACK_PAD);
        // Scrolled to the end: thumb bottom flush with track end.
        let t = thumb_geometry(500., 1000., 500., 500.).unwrap();
        close(t.y + t.height, 500. - TRACK_PAD);
        // Halfway.
        let t = thumb_geometry(500., 1000., 250., 500.).unwrap();
        close(t.y, TRACK_PAD + (496. - 248.) / 2.);
    }

    #[test]
    fn min_thumb_for_huge_content() {
        let t = thumb_geometry(500., 100_000., 0., 500.).unwrap();
        close(t.height, MIN_THUMB);
        let t = thumb_geometry(500., 100_000., 99_500., 500.).unwrap();
        close(t.y + t.height, 500. - TRACK_PAD);
    }

    #[test]
    fn drag_inverse_round_trips() {
        for (vp, content, top) in [
            (500., 1000., 0.),
            (500., 1000., 123.),
            (800., 5000., 4200.),
            (300., 100_000., 50_000.),
            (600., 900., 300.),
        ] {
            let thumb = thumb_geometry(vp, content, top, vp).unwrap();
            let back = scroll_top_for_thumb_y(vp, content, thumb.y, vp);
            close(back, top);
        }
        // Clamps beyond both ends.
        close(scroll_top_for_thumb_y(500., 1000., -50., 500.), 0.);
        close(scroll_top_for_thumb_y(500., 1000., 9999., 500.), 500.);
    }

    #[test]
    fn track_click_pages_but_thumb_click_drags() {
        // Viewport 500, content 2000, at top: thumb ~124 tall at y=2.
        let thumb = thumb_geometry(500., 2000., 0., 500.).unwrap();
        assert_eq!(
            page_scroll_top(500., 2000., 0., 500., thumb.y + 1.),
            None
        );
        // Below the thumb: page down 450.
        close(page_scroll_top(500., 2000., 0., 500., 400.).unwrap(), 450.);
        // Above the thumb while scrolled: page up, clamped at 0.
        close(
            page_scroll_top(500., 2000., 300., 500., 2.).unwrap(),
            0.,
        );
        // Page down clamps at max scroll.
        close(
            page_scroll_top(500., 2000., 1400., 500., 499.).unwrap(),
            1500.,
        );
    }
}
