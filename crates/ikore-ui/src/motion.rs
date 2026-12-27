//! Motion policy, cubic-Bezier curves, and reusable shell transition timings (`4.6.4`, `N188`,
//! `N189`, `N200`, `N201`, `N238`).
//!
//! Every animated surface asks [`reduced_motion`] first so either the Windows "animate controls
//! and elements" accessibility switch or Ikore's own Reduced Motion preference disables motion
//! and swaps transitions to a short `140 ms` fade.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{Animation, Bounds, Pixels, point, px, size};

/// Duration tokens shared across the v4 shell (`4.6.4`).
pub(crate) const RAIL_TRANSITION: Duration = Duration::from_millis(680);
pub(crate) const HOME_ZOOM_IN: Duration = Duration::from_millis(560);
pub(crate) const HOME_ZOOM_REVEAL: Duration = Duration::from_millis(240);
pub(crate) const HOME_ZOOM_OUT: Duration = Duration::from_millis(480);
#[allow(dead_code)]
pub(crate) const CONTAINER_TRANSFORM: Duration = Duration::from_millis(450);
#[allow(dead_code)]
pub(crate) const CONTAINER_REVEAL: Duration = Duration::from_millis(220);
pub(crate) const PANEL_BUTTON_SLIDE: Duration = Duration::from_millis(260);
#[allow(dead_code)]
pub(crate) const TOAST_ENTER: Duration = Duration::from_millis(200);
#[allow(dead_code)]
pub(crate) const TIP_ENTER: Duration = Duration::from_millis(120);
pub(crate) const REDUCED_FADE: Duration = Duration::from_millis(140);

/// App-level reduced motion preference (`N189`), persisted in `runtime_settings`.
static APP_REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

/// Optional deterministic override for visual QA captures (`0` = none, `1` = force normal,
/// `2` = force reduced).
static QA_MOTION_OVERRIDE: AtomicU8 = AtomicU8::new(0);

/// Returns whether the developer enabled Ikore's own Reduced Motion preference (`N189`).
pub(crate) fn app_reduced_motion() -> bool {
    APP_REDUCED_MOTION.load(Ordering::Relaxed)
}

/// Sets Ikore's own Reduced Motion preference (`N189`).
pub(crate) fn set_app_reduced_motion(enabled: bool) {
    APP_REDUCED_MOTION.store(enabled, Ordering::Relaxed);
}

/// Sets a deterministic override used only by offline visual QA scenarios (`4.6.7`).
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn set_qa_motion_override(reduced: Option<bool>) {
    let encoded = match reduced {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    QA_MOTION_OVERRIDE.store(encoded, Ordering::Relaxed);
}

/// Queries the Windows accessibility setting without modifying system state.
pub(crate) fn os_reduced_motion() -> bool {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(
                action: u32,
                parameter: u32,
                value: *mut std::ffi::c_void,
                flags: u32,
            ) -> i32;
        }
        let mut enabled: i32 = 1;
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes exactly one BOOL into this live stack value.
        let ok = unsafe { SystemParametersInfoW(0x1042, 0, (&mut enabled as *mut i32).cast(), 0) };
        ok != 0 && enabled == 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Returns `true` when animations should be reduced (OS accessibility switch OR app preference).
pub(crate) fn reduced_motion() -> bool {
    match QA_MOTION_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => app_reduced_motion() || os_reduced_motion(),
    }
}

/// Evaluates a CSS-compatible cubic Bezier timing function `cubic-bezier(x1, y1, x2, y2)` at
/// normalized progress `x` in `[0.0, 1.0]` using Newton-Raphson with bisection fallback.
pub(crate) fn eval_cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }

    let sample_x = |t: f32| -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t
    };
    let sample_dx = |t: f32| -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * x1 + 6.0 * u * t * (x2 - x1) + 3.0 * t * t * (1.0 - x2)
    };
    let sample_y = |t: f32| -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t
    };

    let mut t = x;
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    for _ in 0..8 {
        let err = sample_x(t) - x;
        if err.abs() < 1e-6 {
            return sample_y(t);
        }
        if err < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        let dx = sample_dx(t);
        if dx.abs() > 1e-6 {
            let next = t - err / dx;
            if next > lo && next < hi {
                t = next;
                continue;
            }
        }
        t = 0.5 * (lo + hi);
    }
    for _ in 0..12 {
        let err = sample_x(t) - x;
        if err.abs() < 1e-6 {
            break;
        }
        if err < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        t = 0.5 * (lo + hi);
    }
    sample_y(t)
}

/// Returns an easing closure for GPUI [`Animation::with_easing`].
pub(crate) fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 {
    move |delta| eval_cubic_bezier(x1, y1, x2, y2, delta)
}

/// Primary shell curve: `cubic-bezier(.3, 0, .1, 1)` (pages, rail elevator, cards, zoom, windows).
pub(crate) fn ease_page(t: f32) -> f32 {
    eval_cubic_bezier(0.3, 0.0, 0.1, 1.0, t)
}

/// Flying chip curve: `cubic-bezier(.4, 0, .2, 1)`.
#[allow(dead_code)]
pub(crate) fn ease_fly(t: f32) -> f32 {
    eval_cubic_bezier(0.4, 0.0, 0.2, 1.0, t)
}

/// Cubic ease-in-out used by canvas flights and elevator waypoint illumination.
#[allow(dead_code)]
pub(crate) fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Cubic ease-out used by subtle reveals and panel slides.
#[allow(dead_code)]
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A spring that starts at 0, goes past 1 and settles exactly on it at `t = 1`.
///
/// `damping` is how fast it calms down and `turns` how many times it swings on the way.
pub(crate) fn spring(t: f32, damping: f32, turns: f32) -> f32 {
    if t >= 1.0 {
        return 1.0;
    }
    let t = t.max(0.0);
    1.0 - (-damping * t).exp() * (std::f32::consts::TAU * turns * t).cos() * (1.0 - t)
}

/// Reusable container-transform interpolation (measured origin rect → target rect, `4.6.4`, `4.6.5`).
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContainerTransform {
    pub(crate) origin: Bounds<Pixels>,
    pub(crate) target: Bounds<Pixels>,
    pub(crate) started_at: Instant,
    pub(crate) duration: Duration,
}

#[allow(dead_code)]
impl ContainerTransform {
    pub(crate) fn start(
        origin: Bounds<Pixels>,
        target: Bounds<Pixels>,
        duration: Duration,
    ) -> Self {
        let effective = if reduced_motion() {
            REDUCED_FADE
        } else {
            duration
        };
        Self {
            origin,
            target,
            started_at: Instant::now(),
            duration: effective,
        }
    }

    /// Returns `(interpolated_bounds, opacity, still_running)` at `now`.
    pub(crate) fn sample(&self, now: Instant) -> (Bounds<Pixels>, f32, bool) {
        let total = self.duration.as_secs_f32().max(0.001);
        let raw =
            (now.saturating_duration_since(self.started_at).as_secs_f32() / total).clamp(0.0, 1.0);
        if raw >= 1.0 {
            return (self.target, 1.0, false);
        }
        if reduced_motion() {
            return (self.target, raw, true);
        }
        let k = ease_page(raw);
        let lerp = |a: f32, b: f32| a + (b - a) * k;
        let bounds = Bounds {
            origin: point(
                px(lerp(
                    f32::from(self.origin.origin.x),
                    f32::from(self.target.origin.x),
                )),
                px(lerp(
                    f32::from(self.origin.origin.y),
                    f32::from(self.target.origin.y),
                )),
            ),
            size: size(
                px(lerp(
                    f32::from(self.origin.size.width),
                    f32::from(self.target.size.width),
                )),
                px(lerp(
                    f32::from(self.origin.size.height),
                    f32::from(self.target.size.height),
                )),
            ),
        };
        (bounds, 0.85 + 0.15 * k, true)
    }
}

/// Standard page/rail transition animation honoring `reduced_motion()` (`4.6.4`).
#[allow(dead_code)]
pub(crate) fn page_animation(duration: Duration) -> Animation {
    if reduced_motion() {
        Animation::new(REDUCED_FADE).with_easing(ease_out_cubic)
    } else {
        Animation::new(duration).with_easing(cubic_bezier(0.3, 0.0, 0.1, 1.0))
    }
}

/// A slow breathing loop for a live indicator (Home's hero dot while a stage runs). Kept off the
/// rail and the footer on purpose: a repeating animation keeps the window repainting.
#[allow(dead_code)]
pub(crate) fn pulse() -> Animation {
    Animation::new(Duration::from_millis(1_500))
        .repeat()
        .with_easing(gpui::pulsating_between(0.45, 1.0))
}

/// The agents canvas's pulse of a running node (feature 25, M1; D7): slower
/// and fainter than `pulse()`, for the border's opacity and its halo. Only
/// running nodes carry it, so a canvas with nothing running asks for no
/// frames.
pub(crate) fn soft_pulse() -> Animation {
    Animation::new(Duration::from_millis(1_500))
        .repeat()
        .with_easing(gpui::pulsating_between(0.35, 0.9))
}

#[cfg(test)]
pub(crate) struct MotionTestGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    app: bool,
    qa: u8,
}

#[cfg(test)]
impl MotionTestGuard {
    pub(crate) fn new() -> Self {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        Self {
            _lock: lock,
            app: app_reduced_motion(),
            qa: QA_MOTION_OVERRIDE.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
impl Drop for MotionTestGuard {
    fn drop(&mut self) {
        set_app_reduced_motion(self.app);
        QA_MOTION_OVERRIDE.store(self.qa, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type MotionGuard = MotionTestGuard;

    #[test]
    fn cubic_bezier_curves_match_endpoints_and_monotonic_shape() {
        assert_eq!(ease_page(0.0), 0.0);
        assert_eq!(ease_page(1.0), 1.0);
        assert_eq!(ease_fly(0.0), 0.0);
        assert_eq!(ease_fly(1.0), 1.0);

        // `cubic-bezier(.3, 0, .1, 1)` accelerates quickly and settles gently, so y(0.5) > 0.75.
        let mid_page = ease_page(0.5);
        assert!(mid_page > 0.75 && mid_page < 0.95, "mid_page={mid_page}");
        let mid_fly = ease_fly(0.5);
        assert!(mid_fly > 0.65 && mid_fly < 0.90, "mid_fly={mid_fly}");

        let mut prev = 0.0_f32;
        for step in 1..=20 {
            let x = step as f32 / 20.0;
            let y = ease_page(x);
            assert!(y >= prev, "ease_page not monotonic at {x}: {y} < {prev}");
            prev = y;
        }
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-5);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-5);
    }

    #[test]
    fn app_reduced_motion_and_qa_override_control_reduced_motion() {
        let _guard = MotionGuard::new();
        set_qa_motion_override(None);
        set_app_reduced_motion(true);
        assert!(app_reduced_motion());
        assert!(reduced_motion());

        set_qa_motion_override(Some(false));
        assert!(!reduced_motion());

        set_qa_motion_override(Some(true));
        assert!(reduced_motion());
    }

    #[test]
    fn container_transform_interpolates_geometry_and_stops_at_completion() {
        let _guard = MotionGuard::new();
        set_qa_motion_override(Some(false));
        let origin = Bounds {
            origin: point(px(10.0), px(20.0)),
            size: size(px(100.0), px(40.0)),
        };
        let target = Bounds {
            origin: point(px(110.0), px(120.0)),
            size: size(px(500.0), px(340.0)),
        };
        let mut transform = ContainerTransform::start(origin, target, CONTAINER_TRANSFORM);
        let t0 = transform.started_at;
        let (mid_bounds, mid_alpha, running) = transform.sample(t0 + Duration::from_millis(225));
        assert!(running);
        assert!(mid_alpha > 0.85 && mid_alpha <= 1.0);
        assert!(mid_bounds.origin.x > origin.origin.x && mid_bounds.origin.x < target.origin.x);
        assert!(
            mid_bounds.size.width > origin.size.width && mid_bounds.size.width < target.size.width
        );

        let (end_bounds, end_alpha, running_end) =
            transform.sample(t0 + Duration::from_millis(500));
        assert!(!running_end);
        assert_eq!(end_bounds, target);
        assert_eq!(end_alpha, 1.0);

        // In reduced motion, container transform skips geometry flight and uses 140 ms fade.
        set_qa_motion_override(Some(true));
        transform = ContainerTransform::start(origin, target, CONTAINER_TRANSFORM);
        assert_eq!(transform.duration, REDUCED_FADE);
        let (reduced_bounds, reduced_alpha, reduced_running) =
            transform.sample(transform.started_at + Duration::from_millis(70));
        assert!(reduced_running);
        assert_eq!(reduced_bounds, target);
        assert!(reduced_alpha > 0.3 && reduced_alpha < 0.7);
    }
}
