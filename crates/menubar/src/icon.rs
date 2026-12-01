//! The menu bar icon: a round glass that fills with liquid as the limit is
//! used up, drawn in code so it shows the real number instead of a fixed picture.
//!
//! The level is the usage of the account a new session would start on, with a
//! wavy surface. The rim and a mark in the middle carry the state.
//! Only the alpha channel matters: macOS tints a template image itself, so the
//! icon follows the light and dark menu bar.

use std::f64::consts::TAU;

/// Icon size in points; the height macOS menu bar artwork is drawn at.
const POINTS: f64 = 18.0;
/// Pixels per point. 2 keeps it sharp on Retina displays.
pub const SCALE: f64 = 2.0;
/// Width and height of the rendered image in pixels.
pub const PIXELS: u32 = (POINTS * SCALE) as u32;

/// The outer rim: radius of its centre line, and its thickness.
const RIM_RADIUS: f64 = 7.45;
const RIM_WIDTH: f64 = 1.25;
/// Radius of the inside of the glass. The gap to the rim keeps the liquid
/// from merging with it when the glass is full.
const GLASS_RADIUS: f64 = 5.75;
/// How strongly the empty part of the glass shows.
const EMPTY_ALPHA: f64 = 0.16;
/// Height and length of the waves on the surface, in points.
const WAVE_HEIGHT: f64 = 0.75;
const WAVE_LENGTH: f64 = 7.0;
/// Shifts the wave sideways so the surface is not symmetric.
const WAVE_PHASE: f64 = 0.6;
/// Samples per pixel along each axis, for smooth edges.
const SAMPLES: u32 = 4;

/// How wide the opening in the rim is in manual mode, as an angle either
/// side of twelve o'clock.
const OPENING: f64 = TAU / 11.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    /// Auto-switch is on and there is room: a closed rim, nothing but liquid.
    Auto,
    /// Auto-switch is off, so the preferred account is used whatever its
    /// usage: the rim is open at the top.
    Manual,
    /// No account has room: an exclamation mark in the glass.
    Alert,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    /// Share of the limit used, 0 to 1. `None` when no usage was reported yet.
    pub used: Option<f64>,
    pub state: State,
}

/// RGBA pixels, `PIXELS` × `PIXELS`, black with the shape in the alpha channel.
pub fn render(glyph: Glyph) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((PIXELS * PIXELS * 4) as usize);
    for py in 0..PIXELS {
        for px in 0..PIXELS {
            let mut total = 0.0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let offset = |sample: u32| (f64::from(sample) + 0.5) / f64::from(SAMPLES);
                    // Position relative to the icon's centre, in points, y pointing down.
                    let x = (f64::from(px) + offset(sx)) / SCALE - POINTS / 2.0;
                    let y = (f64::from(py) + offset(sy)) / SCALE - POINTS / 2.0;
                    total += alpha_at(glyph, x, y);
                }
            }
            let alpha = total / f64::from(SAMPLES * SAMPLES);
            rgba.extend_from_slice(&[0, 0, 0, (alpha * 255.0).round() as u8]);
        }
    }
    rgba
}

fn alpha_at(glyph: Glyph, x: f64, y: f64) -> f64 {
    let distance = x.hypot(y);
    if in_rim(glyph.state, x, y, distance) {
        return 1.0;
    }
    if distance > GLASS_RADIUS {
        return 0.0;
    }
    let liquid = in_liquid(glyph.used, x, y);
    if glyph.state == State::Alert && in_alert(x, y) {
        // Shown only on a nearly full or a dry glass: cut out of the liquid,
        // solid where there is none.
        return if liquid { 0.0 } else { 1.0 };
    }
    if liquid {
        1.0
    } else {
        EMPTY_ALPHA
    }
}

fn in_rim(state: State, x: f64, y: f64, distance: f64) -> bool {
    let on_rim = (distance - RIM_RADIUS).abs() <= RIM_WIDTH / 2.0;
    if state != State::Manual {
        return on_rim;
    }
    // Angle away from twelve o'clock, the same on both sides.
    let from_top = x.abs().atan2(-y);
    // The two ends of the opening are rounded off.
    let end = (x.abs() - RIM_RADIUS * OPENING.sin()).hypot(y + RIM_RADIUS * OPENING.cos());
    (on_rim && from_top >= OPENING) || end <= RIM_WIDTH / 2.0
}

fn in_liquid(used: Option<f64>, x: f64, y: f64) -> bool {
    let Some(used) = used.map(|u| u.clamp(0.0, 1.0)).filter(|u| *u > 0.0) else {
        return false;
    };
    // Waves are tallest at half full and flatten out towards empty and full,
    // where there is no room for them.
    let swell = WAVE_HEIGHT * (4.0 * used * (1.0 - used)).sqrt();
    let surface = GLASS_RADIUS - used * 2.0 * GLASS_RADIUS + swell * (x * TAU / WAVE_LENGTH + WAVE_PHASE).sin();
    y >= surface
}

/// Distance from a vertical stroke running from `top` to `bottom` at `at`.
fn stroke_distance(x: f64, y: f64, at: f64, top: f64, bottom: f64) -> f64 {
    (x - at).hypot(y - y.clamp(top, bottom))
}

/// An exclamation mark: a capsule over a dot.
fn in_alert(x: f64, y: f64) -> bool {
    stroke_distance(x, y, 0.0, -3.0, 0.3) <= 0.95 || x.hypot(y - 2.8) <= 1.05
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alpha of the pixel containing a point given in points from the centre
    /// (x right, y down).
    fn alpha(glyph: Glyph, x: f64, y: f64) -> u8 {
        let pixel = |v: f64| ((v + POINTS / 2.0) * SCALE) as u32;
        render(glyph)[((pixel(y) * PIXELS + pixel(x)) * 4 + 3) as usize]
    }

    fn solid(glyph: Glyph, x: f64, y: f64) -> bool {
        alpha(glyph, x, y) == 255
    }

    /// The faint, empty part of the glass; a little slack for rounding.
    fn empty(glyph: Glyph, x: f64, y: f64) -> bool {
        (f64::from(alpha(glyph, x, y)) - EMPTY_ALPHA * 255.0).abs() <= 1.0
    }

    fn glyph(used: Option<f64>, state: State) -> Glyph {
        Glyph { used, state }
    }

    // A point just off the pixel grid, so it sits inside one pixel.
    const NUDGE: f64 = 0.1;

    #[test]
    fn image_has_the_expected_size_and_is_pure_black() {
        let rgba = render(glyph(Some(0.5), State::Auto));
        assert_eq!(rgba.len(), (PIXELS * PIXELS * 4) as usize);
        assert!(rgba.chunks(4).all(|p| p[..3] == [0, 0, 0]));
        assert_eq!(rgba[3], 0, "corners are transparent");
    }

    #[test]
    fn glass_fills_from_the_bottom() {
        let third = glyph(Some(0.3), State::Auto);
        assert!(solid(third, NUDGE, 4.5), "near the bottom is under the surface");
        assert!(empty(third, NUDGE, 0.0), "the middle is not");
        assert!(empty(third, NUDGE, -4.5), "nor is the top");

        let most = glyph(Some(0.8), State::Auto);
        assert!(solid(most, NUDGE, 0.0));
        assert!(empty(most, NUDGE, -4.8));

        let full = glyph(Some(1.0), State::Auto);
        assert!(solid(full, NUDGE, -5.0) && solid(full, NUDGE, 5.0));
    }

    #[test]
    fn nothing_reported_and_nothing_used_are_both_an_empty_glass() {
        for used in [None, Some(0.0)] {
            let glass = glyph(used, State::Auto);
            assert!(empty(glass, NUDGE, 5.0) && empty(glass, NUDGE, -5.0));
        }
    }

    #[test]
    fn surface_is_wavy_in_the_middle_and_flat_at_the_ends() {
        // Height of the liquid column at a given x: how many pixels are solid.
        let column = |used: f64, x: f64| {
            let glass = glyph(Some(used), State::Auto);
            (0..PIXELS).filter(|py| solid(glass, x, f64::from(*py) / SCALE - POINTS / 2.0 + NUDGE)).count()
        };
        // A crest and a trough differ in height; a full glass has neither.
        assert_ne!(column(0.5, -1.0), column(0.5, 2.5));
        assert_eq!(column(1.0, -1.0), column(1.0, 1.0));
    }

    #[test]
    fn rim_is_always_drawn_and_never_touches_the_liquid() {
        for used in [None, Some(1.0)] {
            let glass = glyph(used, State::Auto);
            assert!(solid(glass, NUDGE, -RIM_RADIUS) && solid(glass, RIM_RADIUS - NUDGE, NUDGE));
            assert_eq!(alpha(glass, NUDGE, 6.3), 0, "clear gap between rim and glass");
        }
    }

    #[test]
    fn manual_mode_opens_the_rim_at_the_top_and_nowhere_else() {
        let manual = glyph(Some(0.5), State::Manual);
        assert_eq!(alpha(manual, NUDGE, -RIM_RADIUS), 0, "open at twelve o'clock");
        assert!(solid(manual, NUDGE, RIM_RADIUS - NUDGE), "closed at six");
        assert!(solid(manual, RIM_RADIUS - NUDGE, NUDGE) && solid(manual, -RIM_RADIUS + NUDGE, NUDGE));
        // The liquid is the same as in auto mode.
        let auto = glyph(Some(0.5), State::Auto);
        for y in [-4.0, 0.0, 4.0] {
            assert_eq!(alpha(manual, NUDGE, y), alpha(auto, NUDGE, y));
        }
    }

    #[test]
    fn alert_mark_is_solid_on_a_dry_glass_and_cut_out_of_a_full_one() {
        let dry_alert = glyph(None, State::Alert);
        assert!(solid(dry_alert, NUDGE, -2.0), "stem");
        assert!(solid(dry_alert, NUDGE, 2.8), "dot");
        assert!(alpha(dry_alert, NUDGE, 1.5) < 160, "a visible gap between them");

        let full_alert = glyph(Some(1.0), State::Alert);
        assert_eq!(alpha(full_alert, NUDGE, -2.0), 0, "stem is cut out of the liquid");
        assert!(solid(full_alert, 2.5, NUDGE), "liquid beside it");

        // The mark belongs to the alert state only.
        assert!(empty(glyph(None, State::Auto), NUDGE, -2.0));
        assert!(empty(glyph(None, State::Manual), NUDGE, -2.0));
    }
}
