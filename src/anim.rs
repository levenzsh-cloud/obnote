//! Micro-animation interpolation (L3): sidebar expand/collapse
//! (~150ms width slide, content clipped at its final width so text
//! never reflows mid-animation) and the new-tab fade-in. The pure
//! easing/interpolation math lives here for unit tests; main.rs
//! drives it with a GPUI executor tick while an animation runs.
//! Tab *close* has no exit animation: the layout tree removes the
//! tab synchronously (and persists), so a collapsing ghost would
//! need deferred removal across persist/undo paths — documented in
//! docs/interaction-fixes.md instead of faked.

/// Sidebar slide duration (Obsidian feels ~150ms).
pub const SIDEBAR_MS: u128 = 150;
/// New-tab fade-in duration.
pub const TAB_FADE_MS: u128 = 140;
/// Animation tick interval while anything is animating.
pub const TICK_MS: u64 = 16;

pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Interpolated width `elapsed_ms` into a `duration_ms` slide from
/// `from` to `to`. Endpoints are exact; overshoot never happens
/// (ease-out cubic is monotonic on [0, 1]).
pub fn width_at(from: f32, to: f32, elapsed_ms: u128, duration_ms: u128) -> f32 {
    if duration_ms == 0 || elapsed_ms >= duration_ms {
        return to;
    }
    let t = elapsed_ms as f32 / duration_ms as f32;
    from + (to - from) * ease_out_cubic(t)
}

/// Fade-in opacity for a freshly opened tab.
pub fn fade_at(elapsed_ms: u128, duration_ms: u128) -> f32 {
    if duration_ms == 0 || elapsed_ms >= duration_ms {
        return 1.;
    }
    ease_out_cubic(elapsed_ms as f32 / duration_ms as f32)
}

pub fn finished(elapsed_ms: u128, duration_ms: u128) -> bool {
    elapsed_ms >= duration_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_endpoints_and_monotonic() {
        assert_eq!(ease_out_cubic(0.), 0.);
        assert_eq!(ease_out_cubic(1.), 1.);
        assert_eq!(ease_out_cubic(-1.), 0.);
        assert_eq!(ease_out_cubic(2.), 1.);
        let mut prev = 0.;
        for i in 1..=10 {
            let v = ease_out_cubic(i as f32 / 10.);
            assert!(v > prev, "monotonic at {i}");
            prev = v;
        }
        // Ease-out: past halfway at the temporal midpoint.
        assert!(ease_out_cubic(0.5) > 0.8);
    }

    #[test]
    fn width_interpolation_expand_and_collapse() {
        assert_eq!(width_at(0., 260., 0, SIDEBAR_MS), 0.);
        assert_eq!(width_at(0., 260., SIDEBAR_MS, SIDEBAR_MS), 260.);
        assert_eq!(width_at(0., 260., 9999, SIDEBAR_MS), 260.);
        let mid = width_at(0., 260., SIDEBAR_MS / 2, SIDEBAR_MS);
        assert!(mid > 200. && mid < 260., "mid={mid}");
        assert_eq!(width_at(280., 0., 0, SIDEBAR_MS), 280.);
        assert_eq!(width_at(280., 0., SIDEBAR_MS, SIDEBAR_MS), 0.);
        let mid = width_at(280., 0., SIDEBAR_MS / 2, SIDEBAR_MS);
        assert!(mid > 0. && mid < 80., "mid={mid}");
        assert_eq!(width_at(10., 20., 5, 0), 20.);
    }

    #[test]
    fn fade_and_finished() {
        assert_eq!(fade_at(0, TAB_FADE_MS), 0.);
        assert_eq!(fade_at(TAB_FADE_MS, TAB_FADE_MS), 1.);
        assert!(fade_at(TAB_FADE_MS / 2, TAB_FADE_MS) > 0.5);
        assert!(!finished(0, SIDEBAR_MS));
        assert!(finished(SIDEBAR_MS, SIDEBAR_MS));
    }
}
