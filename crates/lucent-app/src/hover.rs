//! The glass droplet's motion, ported from the glass part of `attachMagnifier` in src/lib/magnify.ts:
//! an envelope eased in / out, the cursor X through a critically damped spring (its velocity leans the
//! droplet), Y across the pill. `step` says whether anything is still moving; once it is not, the app
//! stops redrawing (0 GPU while the cursor rests or is away).

use lucent_render::Hover;

/// Envelope / radius / Y easing rate, 1/s (settles in ~0.22 s, no overshoot).
const SPRING: f32 = 34.0;
/// Angular frequency of the cursor spring, rad/s (~45 px lag at a fast 1000 px/s swipe).
const GLASS_OMEGA: f32 = 45.0;

/// One exact step of a critically damped spring toward `target` (no overshoot at any dt).
pub fn spring_step(x: f32, v: f32, target: f32, omega: f32, dt: f32) -> (f32, f32) {
    let d = x - target;
    let e = (-omega * dt).exp();
    let c = (v + omega * d) * dt;
    (target + (d + c) * e, (v - c * omega) * e)
}

#[derive(Default)]
pub struct Droplet {
    glass: f32,
    lift_velocity: f32,
    radius_velocity: f32,
    x: f32,
    vel: f32,
    y: f32,
    radius: f32,
}

impl Droplet {
    pub fn new(pill_h: f32) -> Droplet {
        Droplet { y: 1.0, radius: pill_h * 0.6, ..Default::default() }
    }

    /// Advance by `dt` seconds. `cursor`: CSS px from the pill's top-left corner; `inside`: over the pill;
    /// `strip_radius`: the magnifier's droplet radius while the cursor is over the icon strip (else the
    /// whole-capsule radius). Docked at the bottom, the droplet swells upward (`lift_dir` −1). Returns true while
    /// still moving.
    pub fn step(&mut self, dt: f32, cursor: (f32, f32), inside: bool, pill_h: f32, strip_radius: Option<f32>) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let k = 1.0 - (-dt * 22.).exp();
        let target = if inside { 1.0 } else { 0.0 };
        let radius_target = if inside { strip_radius.unwrap_or(pill_h * 0.6) } else { self.radius };
        let from_rest = self.glass < 0.02 && inside;
        (self.glass, self.lift_velocity) = spring_step(self.glass, self.lift_velocity, target,
            if inside { SPRING + 5. } else { SPRING }, dt);
        if !inside && self.glass < 0.003 && self.lift_velocity.abs() < 0.12 {
            *self = Self::new(pill_h);
            return false;
        }
        // A monitor handoff or a remote pointer jump is not a swipe.
        let jump = inside && (cursor.0 - self.x).abs() > (pill_h * 5.).max(230.);
        if from_rest || jump {
            (self.radius, self.radius_velocity) = (radius_target, 0.);
            (self.x, self.vel) = (cursor.0, 0.0);
        } else if inside {
            (self.radius, self.radius_velocity) = spring_step(self.radius, self.radius_velocity, radius_target, SPRING, dt);
            (self.x, self.vel) = spring_step(self.x, self.vel, cursor.0, GLASS_OMEGA, dt);
        } else {
            // Let go at the last contact point. Outside coordinates can be sentinels.
            self.vel *= (-24. * dt).exp();
            self.radius_velocity = 0.;
        }
        let mut moving = (target - self.glass).abs() > 0.003 || self.lift_velocity.abs() > 0.12
            || (radius_target - self.radius).abs() > 0.05 || self.radius_velocity.abs() > 2.;
        moving |= self.vel.abs() > 2.0;
        let lift_dir = -1.0;
        let half = (pill_h / 2.0).max(1.0);
        let gy = (((cursor.1 - half) / half) * lift_dir).clamp(-1.0, 1.0);
        let gy = if inside { gy } else { self.y };
        self.y += (gy - self.y) * k;
        moving |= (gy - self.y).abs() > 0.003;
        moving
    }

    pub fn hover(&self) -> Hover {
        Hover { active: if self.glass < 0.003 { 0.0 } else { self.glass }, x: self.x, vel: self.vel, y: self.y, radius: self.radius, ..Hover::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_tracks_real_contact_and_does_not_chase_a_monitor_jump() {
        for hz in [30., 60., 144., 240.] {
            let mut d = Droplet::new(54.);
            for _ in 0..hz as usize {
                d.step(1./hz, (100.,27.), true,54.,Some(30.));
            }
            d.step(1./hz, (-10000.,-10000.),false,54.,None);
            assert!((d.hover().x - 100.).abs() < 0.05);
            d.step(1./hz, (1100.,27.),true,54.,None);
            assert_eq!(d.hover().x,1100.);
            assert_eq!(d.hover().vel,0.);
            for _ in 0..hz as usize { d.step(1./hz, (-10000.,0.),false,54.,None); }
            assert_eq!(d.hover().active,0.);
        }
    }

    #[test]
    fn the_spring_never_overshoots_and_settles() {
        let (mut x, mut v) = (0.0f32, 0.0f32);
        for _ in 0..120 {
            (x, v) = spring_step(x, v, 100.0, GLASS_OMEGA, 1.0 / 60.0);
            assert!(x <= 100.0 + 1e-3);
        }
        assert!((x - 100.0).abs() < 0.01 && v.abs() < 0.1);
    }

    #[test]
    fn the_droplet_rises_under_the_cursor_then_sleeps_once_it_left() {
        let mut d = Droplet::new(48.0);
        assert!(d.step(1.0 / 60.0, (300.0, 24.0), true, 48.0, None));
        assert_eq!(d.hover().x, 300.0, "enters under the cursor");
        let mut frames = 0;
        while d.step(1.0 / 60.0, (300.0, 24.0), true, 48.0, None) {
            frames += 1;
            assert!(frames < 120, "settles while the cursor rests");
        }
        assert!(d.hover().active > 0.99 && d.hover().y.abs() < 0.01);
        // Leaves: the envelope decays, then nothing moves any more and the hover is fully off.
        let mut frames = 0;
        while d.step(1.0 / 60.0, (300.0, 80.0), false, 48.0, None) {
            frames += 1;
            assert!(frames < 120, "settles after leaving");
        }
        assert_eq!(d.hover().active, 0.0);
    }
}
