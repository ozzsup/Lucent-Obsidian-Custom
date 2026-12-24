//! Dock magnification, ported from src/lib/magnify.ts (same constants, same maths): local compression around
//! the cursor (hovered ~1.34x, neighbours ~0.84x / ~0.92x), the point under the cursor kept fixed, the strip
//! clamped to its resting bounds, icons capped inside the capsule plus the glass bulge. Bottom dock only (the
//! side docks come with Step 2b's multi-edge work).

/// Scale by distance from the cursor in slots: hovered, 1st neighbours, 2nd neighbours, rest.
pub const MAG_PROFILE: [f32; 4] = [1.34, 0.84, 0.92, 1.0];
pub const MAG_PEAK: f32 = MAG_PROFILE[0];
pub const MAG_LIFT: f32 = 4.0;
/// How far the glass capsule swells over the hovered icon (px, toward the screen centre).
pub const GLASS_BULGE: f32 = 15.0;
/// Envelope / scale easing rate, 1/s (settles in ~0.22 s, no overshoot).
const RISE: f32 = 43.0;
const RELEASE: f32 = 33.0;

/// Profile value at a (fractional) slot distance; cosine-eased between the key points.
pub fn magnify_scale(distance_in_slots: f32) -> f32 {
    let x = distance_in_slots.abs();
    let last = (MAG_PROFILE.len() - 1) as f32;
    if !x.is_finite() || x >= last {
        return 1.0;
    }
    let i = x.floor() as usize;
    let k = (1.0 - (std::f32::consts::PI * (x - i as f32)).cos()) / 2.0;
    MAG_PROFILE[i] + (MAG_PROFILE[i + 1] - MAG_PROFILE[i]) * k
}

/// « Icons stay in their place »: a smooth bell, like the macOS Dock. The hovered icon grows most, its neighbours a
/// little, none shrinks: +32 %, ~+13 % one slot away, ~+1 % two slots away.
pub fn bell_scale(distance_in_slots: f32) -> f32 {
    const PEAK: f32 = 0.32;
    const SIGMA: f32 = 0.75;
    let x = distance_in_slots;
    if !x.is_finite() {
        return 1.0;
    }
    1.0 + PEAK * (-(x * x) / (2.0 * SIGMA * SIGMA)).exp()
}

/// Lay a strip out with the given scales: slots packed with their resting gaps, the strip point under `cursor_x`
/// kept fixed, then clamped inside the resting bounds. Returns (final scales, shift of each slot).
pub fn layout_strip(lefts: &[f32], widths: &[f32], scales_in: &[f32], cursor_x: f32) -> (Vec<f32>, Vec<f32>) {
    let n = lefts.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let a = lefts[0];
    let b = lefts[n - 1] + widths[n - 1];
    let gaps: Vec<f32> = (0..n - 1).map(|i| lefts[i + 1] - (lefts[i] + widths[i])).collect();
    let gap_sum: f32 = gaps.iter().sum();
    let width_sum: f32 = widths.iter().sum();
    let mut scales = scales_in.to_vec();
    let total = |scales: &[f32]| scales.iter().zip(widths).map(|(s, w)| s * w).sum::<f32>() + gap_sum;
    // Never wider than at rest: shave the excess off every slot uniformly.
    let excess = total(&scales) - (b - a);
    if excess > 1e-6 && width_sum > 0.0 {
        let delta = excess / width_sum;
        for s in &mut scales {
            *s -= delta;
        }
    }
    let mut packed = Vec::with_capacity(n);
    let mut x = 0.0;
    for i in 0..n {
        packed.push(x);
        x += widths[i] * scales[i] + gaps.get(i).copied().unwrap_or(0.0);
    }
    let t = total(&scales);
    // The packed position of the strip point under the cursor (in a slot or in a gap).
    let c = cursor_x.clamp(a, b);
    let mut anchor = 0.0;
    for i in 0..n {
        let end = lefts[i] + widths[i];
        if c <= end {
            let phi = if widths[i] > 0.0 { ((c - lefts[i]) / widths[i]).max(0.0) } else { 0.0 };
            anchor = packed[i] + phi * widths[i] * scales[i];
            break;
        }
        if i < n - 1 && c < lefts[i + 1] {
            let psi = if gaps[i] > 0.0 { (c - end) / gaps[i] } else { 0.0 };
            anchor = packed[i] + widths[i] * scales[i] + psi * gaps[i];
            break;
        }
    }
    let start = (a + (b - a) - t).min(a.max(c - anchor));
    let shifts = (0..n).map(|i| start + packed[i] + widths[i] * scales[i] / 2.0 - (lefts[i] + widths[i] / 2.0)).collect();
    (scales, shifts)
}

/// Largest icon scale that keeps an icon of `icon_half` (half height) centred at `center` inside the capsule
/// [`top`, `bottom`] (+ `bulge` above it) after a lift of `lift` px, for a dock at the bottom of the screen.
pub fn max_icon_scale(center: f32, icon_half: f32, top: f32, bottom: f32, bulge: f32, lift: f32) -> f32 {
    if icon_half <= 0.0 {
        return MAG_PEAK;
    }
    let margin = 1.5;
    let toward_centre = (center - top) + bulge - margin - lift;
    let toward_edge = (bottom - center) - margin;
    MAG_PEAK.min(toward_centre / icon_half).min(toward_edge / icon_half).max(1.0)
}

/// Per-slot output of one step, in screen order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlotMotion {
    pub shift: f32,
    pub scale: f32,
    /// Toward the screen centre: negative = up for a bottom dock.
    pub lift: f32,
}

/// The magnifier's springs for one icon strip.
#[derive(Default)]
pub struct Magnifier {
    velocities: Vec<f32>,
    scales: Vec<f32>,
}

pub struct Step {
    pub slots: Vec<SlotMotion>,
    /// Index (screen order) of the largest icon.
    pub best: Option<usize>,
    /// Something still heads for its target.
    pub moving: bool,
    /// Glass droplet radius target over the strip (0.6 slot), when the cursor is over it.
    pub radius: Option<f32>,
}

impl Magnifier {
    /// `slots`: resting `(left, width)` in screen order, pill-local px; `cursor_x`: pill-local; `inside`: over the
    /// dock. Time is in seconds. In place each icon grows in its own slot,
    /// nothing slides sideways.
    pub fn step(&mut self, dt: f32, slots: &[(f32, f32)], cursor_x: f32, inside: bool, cap: f32, in_place: bool) -> Step {
        let n = slots.len();
        // The icons' springs cross while the strip mirrors (a live switch to Arabic) or a dragged icon passes the
        // last one: no magnification until they are back in screen order (`clamp(left, right)` panicked).
        if slots.windows(2).any(|p| p[1].0 < p[0].0) {
            self.reset();
            return Step { slots: vec![SlotMotion { shift: 0.0, scale: 1.0, lift: 0.0 }; n], best: None, moving: false, radius: None };
        }
        if self.scales.len() != n {
            self.scales = vec![1.0; n];
            self.velocities = vec![0.0; n];
        }
        let mut moving = false;
        let (left, right) = if n > 0 { (slots[0].0, slots[n - 1].0 + slots[n - 1].1) } else { (0.0, 0.0) };
        let slot = if n > 0 { (right - left) / n as f32 } else { 0.0 };
        let over = n > 0 && inside && cursor_x >= left - slot * 0.25 && cursor_x <= right + slot * 0.25;
        let dt = dt.clamp(0.,0.05);
        let cx = cursor_x.clamp(left, right);
        for (i, &(l, w)) in slots.iter().enumerate() {
            let distance = (cx - (l + w / 2.0)) / slot.max(1.0);
            let profile = if in_place { bell_scale(distance) } else { magnify_scale(distance) };
            let target = if over { profile.min(cap) } else { 1. };
            if self.scales[i] == target && self.velocities[i] == 0. { continue; }
            let rate = if target > self.scales[i] { RISE } else { RELEASE };
            let (s,v) = crate::hover::spring_step(self.scales[i], self.velocities[i],target,rate,dt);
            self.scales[i] = s.clamp(if in_place {1.} else {0.01},cap.max(1.));
            self.velocities[i] = if self.scales[i] == s {v} else {0.};
            if (target - self.scales[i]).abs() > 0.001 || self.velocities[i].abs() > 0.03 {
                moving = true;
            } else {
                self.scales[i] = target;
                self.velocities[i] = 0.;
            }
        }
        let (scales, shifts) = if in_place {
            (self.scales.clone(), vec![0.0; n])
        } else {
            let lefts: Vec<f32> = slots.iter().map(|s| s.0).collect();
            let widths: Vec<f32> = slots.iter().map(|s| s.1).collect();
            layout_strip(&lefts, &widths, &self.scales, cx)
        };
        let mut best: Option<usize> = None;
        let out = (0..n)
            .map(|i| {
                if best.is_none_or(|b| scales[i] > scales[b]) {
                    best = Some(i);
                }
                let grow = (scales[i] - 1.0).max(0.0) / (MAG_PEAK - 1.0);
                SlotMotion { shift: shifts[i], scale: scales[i], lift: -MAG_LIFT * grow }
            })
            .collect();
        Step { slots: out, best, moving, radius: over.then_some(slot * 0.6) }
    }

    /// Immediately at rest (drag start, layout change mid-hover keeps the weight).
    pub fn reset(&mut self) {
        self.velocities.clear();
        self.scales.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_matches_magnify_ts() {
        assert_eq!(magnify_scale(0.0), 1.34);
        assert_eq!(magnify_scale(1.0), 0.84);
        assert_eq!(magnify_scale(-2.0), 0.92);
        assert_eq!(magnify_scale(3.0), 1.0);
        assert_eq!(magnify_scale(f32::NAN), 1.0);
        // Cosine easing: halfway between the peak and the first neighbour.
        assert!((magnify_scale(0.5) - (1.34 + 0.84) / 2.0).abs() < 1e-6);
    }

    #[test]
    fn the_strip_keeps_its_bounds_and_the_point_under_the_cursor() {
        let lefts = [0.0, 44.0, 88.0, 132.0, 176.0];
        let widths = [42.0; 5];
        let scales: Vec<f32> = lefts.iter().map(|l| magnify_scale((109.0 - (l + 21.0)) / 44.0)).collect();
        let (s, shifts) = layout_strip(&lefts, &widths, &scales, 109.0);
        // Never wider than at rest.
        let total: f32 = s.iter().zip(widths).map(|(s, w)| s * w).sum::<f32>() + 8.0;
        assert!(total <= 218.0 + 1e-3);
        let first = lefts[0] + 21.0 + shifts[0] - 21.0 * s[0];
        let last = lefts[4] + 21.0 + shifts[4] + 21.0 * s[4];
        assert!(first >= -1e-3 && last <= 218.0 + 1e-3);
        // The centre slot is under the cursor and stays centred there.
        assert!((lefts[2] + 21.0 + shifts[2] - 109.0).abs() < 1e-3);
        assert!(s[2] > 1.3 && s[1] < 0.9);
    }

    #[test]
    fn icons_never_leave_the_capsule() {
        // 48 px bar, icon 30 centred at 24: the bulge leaves room for the full peak, a rigid capsule caps the
        // lifted icon at (24 - 1.5 - 4) / 15.
        assert_eq!(max_icon_scale(24.0, 15.0, 0.0, 48.0, GLASS_BULGE, MAG_LIFT), MAG_PEAK);
        assert!((max_icon_scale(24.0, 15.0, 0.0, 48.0, 0.0, MAG_LIFT) - 18.5 / 15.0).abs() < 1e-6);
        assert_eq!(max_icon_scale(24.0, 0.0, 0.0, 48.0, 0.0, 0.0), MAG_PEAK);
    }

    #[test]
    fn crossed_slots_rest_instead_of_panicking() {
        // Mid-mirror: the first slot's spring is already right of the last one.
        let slots = [(812.0, 42.0), (700.0, 42.0), (666.0, 42.0)];
        let mut m = Magnifier::default();
        let s = m.step(0.3, &slots, 720.0, true, MAG_PEAK, false);
        assert!(s.slots.iter().all(|m| m.scale == 1.0 && m.shift == 0.0) && s.best.is_none() && s.radius.is_none());
    }

    #[test]
    fn icons_growing_in_place_never_slide_nor_shrink() {
        let slots = [(0.0, 42.0), (44.0, 42.0), (88.0, 42.0), (132.0, 42.0)];
        let mut m = Magnifier::default();
        let k = 1.0 / 60.;
        // The cursor sweeps the strip, then rests on the second icon.
        for i in 0..400 {
            let x = if i < 200 { i as f32 } else { 65.0 };
            let s = m.step(k, &slots, x, true, MAG_PEAK, true);
            assert!(s.slots.iter().all(|m| m.shift == 0.0 && m.scale >= 1.0 && m.scale <= MAG_PEAK), "{:?}", s.slots);
        }
        let s = m.step(k, &slots, 65.0, true, MAG_PEAK, true);
        assert!(!s.moving && s.best == Some(1) && s.slots[1].scale > 1.3 && s.slots[1].lift < -3.0);
        assert!(s.slots[0].scale > 1.05 && s.slots[0].scale < s.slots[1].scale);
        assert_eq!(s.radius, Some(174.0f32 / 4.0 * 0.6), "the bulge is the same either way");
        // A rigid capsule still caps them.
        assert!((0..200).map(|_| m.step(k, &slots, 65.0, true, 1.1, true)).last().unwrap().slots.iter().all(|m| m.scale <= 1.101));
    }

    #[test]
    fn the_magnifier_grows_then_settles_back() {
        let slots = [(0.0, 42.0), (44.0, 42.0), (88.0, 42.0)];
        let mut m = Magnifier::default();
        let k = 1.0 / 60.;
        let mut step = m.step(k, &slots, 65.0, true, MAG_PEAK, false);
        for _ in 0..120 {
            step = m.step(k, &slots, 65.0, true, MAG_PEAK, false);
        }
        assert!(!step.moving && step.best == Some(1) && step.slots[1].scale > 1.3 && step.slots[1].lift < -3.0);
        // magnify.ts: slot = strip width / count (130 / 3 here), not the 44 px pitch.
        assert_eq!(step.radius, Some(130.0f32 / 3.0 * 0.6));
        let mut frames = 0;
        loop {
            let s = m.step(k, &slots, 65.0, false, MAG_PEAK, false);
            if !s.moving && s.slots.iter().all(|m| (m.scale - 1.0).abs() < 0.002) {
                break;
            }
            frames += 1;
            assert!(frames < 120, "settles once the cursor left");
        }
    }
}
