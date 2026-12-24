use std::time::{Duration, Instant};

pub const BUTTON_PRESS_HOLD: Duration = Duration::from_millis(300);

/// Keeps a button in its pressed (rounded-square + accent) state while held down
/// and for 0.3s after press/click, scheduling an exact repaint when the hold expires.
pub fn button_press_hold(
    ctx: &egui::Context,
    id: egui::Id,
    raw_pressed: bool,
    clicked: bool,
) -> bool {
    let hold_id = id.with("m3_press_hold_until");
    let now = Instant::now();
    let mut until = ctx.data(|d| d.get_temp::<Instant>(hold_id));
    if raw_pressed || clicked {
        let target = now + BUTTON_PRESS_HOLD;
        until = Some(target);
        ctx.data_mut(|d| d.insert_temp(hold_id, target));
    }
    if let Some(deadline) = until
        && now < deadline
    {
        ctx.request_repaint_after(deadline.saturating_duration_since(now));
        return true;
    }
    false
}

/// Exact closed-form analytical damped harmonic spring step (frame-rate invariant from 60 Hz to 520+ Hz).
pub fn spring_step(
    x: f32,
    v: f32,
    target: f32,
    dt: f32,
    response: f32,
    damping_fraction: f32,
) -> (f32, f32, bool) {
    if !target.is_finite() {
        return (0.0, 0.0, true);
    }
    if !x.is_finite() || !v.is_finite() {
        return (target, 0.0, true);
    }
    if !dt.is_finite() || dt <= 0.0 {
        let settled = (x - target).abs() < 0.0008 && v.abs() < 0.0008;
        return if settled {
            (target, 0.0, true)
        } else {
            (x, v, false)
        };
    }

    let dt = dt.min(0.05);
    let omega = std::f32::consts::TAU / response.max(0.12);
    let zeta = damping_fraction.clamp(0.2, 1.5);
    let u0 = x - target;

    let (u, v_new) = if zeta < 0.999 {
        let omega_d = omega * (1.0 - zeta * zeta).sqrt();
        let exp = (-zeta * omega * dt).exp();
        let c1 = u0;
        let c2 = (v + zeta * omega * u0) / omega_d;
        let theta = omega_d * dt;
        let (sin_t, cos_t) = theta.sin_cos();
        let u = exp * (c1 * cos_t + c2 * sin_t);
        let vel = exp
            * ((c2 * omega_d - zeta * omega * c1) * cos_t
                - (c1 * omega_d + zeta * omega * c2) * sin_t);
        (u, vel)
    } else if zeta <= 1.001 {
        let exp = (-omega * dt).exp();
        let c1 = u0;
        let c2 = v + omega * u0;
        let u = exp * (c1 + c2 * dt);
        let vel = exp * (c2 - omega * (c1 + c2 * dt));
        (u, vel)
    } else {
        let s = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - s);
        let r2 = -omega * (zeta + s);
        let denom = r1 - r2;
        let c1 = (v - r2 * u0) / denom;
        let c2 = (r1 * u0 - v) / denom;
        let e1 = (r1 * dt).exp();
        let e2 = (r2 * dt).exp();
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    };

    let next_x = target + u;
    if !next_x.is_finite() || !v_new.is_finite() {
        return (target, 0.0, true);
    }
    if (next_x - target).abs() < 0.0008 && v_new.abs() < 0.0008 {
        (target, 0.0, true)
    } else {
        (next_x, v_new, false)
    }
}

#[derive(Clone, Copy)]
struct SpringState {
    x: f32,
    v: f32,
    last_t: Instant,
    settled: bool,
}

/// Reset a spring animation's position and velocity to `value` using the current wall-clock time.
pub fn spring_reset(ctx: &egui::Context, id: egui::Id, value: f32) {
    let val = if value.is_finite() { value } else { 0.0 };
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            SpringState {
                x: val,
                v: 0.0,
                last_t: Instant::now(),
                settled: false,
            },
        );
    });
}

/// Initialize a spring animation to `value` only if no state is currently stored for `id`.
pub fn spring_init_if_missing(ctx: &egui::Context, id: egui::Id, value: f32) {
    if ctx.data(|d| d.get_temp::<SpringState>(id)).is_none() {
        spring_reset(ctx, id, value);
    }
}

/// Apple SwiftUI / CASpringAnimation-style wall-clock damped harmonic spring physics.
pub fn spring_animate(
    ctx: &egui::Context,
    id: egui::Id,
    target: f32,
    response: f32,
    damping_fraction: f32,
) -> f32 {
    if !target.is_finite() {
        return 0.0;
    }
    let Some(mut state) = ctx.data(|d| d.get_temp::<SpringState>(id)) else {
        let now = Instant::now();
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                SpringState {
                    x: target,
                    v: 0.0,
                    last_t: now,
                    settled: true,
                },
            );
        });
        return target;
    };

    if state.settled {
        if (target - state.x).abs() < 0.0008 {
            return target;
        }
        state.last_t = Instant::now();
        state.settled = false;
        ctx.data_mut(|d| d.insert_temp(id, state));
        ctx.request_repaint();
        return state.x;
    }

    let now = Instant::now();
    let raw_dt = now.saturating_duration_since(state.last_t).as_secs_f32();
    if raw_dt < 1e-6 {
        ctx.request_repaint();
        return state.x;
    }

    let (x, v, settled) = spring_step(state.x, state.v, target, raw_dt, response, damping_fraction);
    if !settled {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            SpringState {
                x,
                v,
                last_t: now,
                settled,
            },
        );
    });
    x
}

pub fn spring_scale(ctx: &egui::Context, id: egui::Id, hovered: bool, pressed: bool) -> f32 {
    let target = if pressed {
        0.91
    } else if hovered {
        1.05
    } else {
        1.0
    };
    spring_animate(ctx, id.with("apple_sp_s"), target, 0.34, 0.68).clamp(0.86, 1.12)
}

pub fn spring_stretch_scale(
    ctx: &egui::Context,
    id: egui::Id,
    hovered: bool,
    pressed: bool,
) -> egui::Vec2 {
    let (tx, ty) = if pressed {
        (1.045, 0.935)
    } else if hovered {
        (1.03, 1.03)
    } else {
        (1.0, 1.0)
    };
    let sx = spring_animate(ctx, id.with("m3e_sx"), tx, 0.30, 0.66).clamp(0.86, 1.12);
    let sy = spring_animate(ctx, id.with("m3e_sy"), ty, 0.30, 0.66).clamp(0.86, 1.12);
    egui::Vec2::new(sx, sy)
}

pub fn morph_radius(ctx: &egui::Context, id: egui::Id, height: f32, squared: bool) -> f32 {
    let t = spring_animate(
        ctx,
        id.with("apple_sp_r"),
        if squared { 1.0 } else { 0.0 },
        0.36,
        0.78,
    )
    .clamp(0.0, 1.0);
    let full_round = height * 0.5;
    let rounded_sq = (height * 0.28).clamp(6.0, 10.0).min(full_round);
    full_round + (rounded_sq - full_round) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_step_remains_stable_even_with_tiny_response_or_nan() {
        let (x, v, settled) = spring_step(f32::NAN, f32::INFINITY, 1.0, 0.016, 0.2, 0.7);
        assert_eq!((x, v, settled), (1.0, 0.0, true));

        let mut cur_x = 0.0_f32;
        let mut cur_v = 0.0_f32;
        for _ in 0..120 {
            let (nx, nv, done) = spring_step(cur_x, cur_v, 1.0, 0.05, 0.01, 0.5);
            assert!(nx.is_finite() && nv.is_finite());
            assert!(nx.abs() < 2.0, "spring diverged: {nx}");
            cur_x = nx;
            cur_v = nv;
            if done {
                break;
            }
        }
        assert!((cur_x - 1.0).abs() < 0.01);
    }

    #[test]
    fn spring_step_is_frame_rate_invariant_for_520hz() {
        let sim = |hz: usize, total_secs: f32| -> (f32, f32) {
            let steps = (total_secs * hz as f32).round() as usize;
            let dt = total_secs / steps as f32;
            let mut x = 0.0_f32;
            let mut v = 0.0_f32;
            for _ in 0..steps {
                let (nx, nv, _) = spring_step(x, v, 1.0, dt, 0.36, 0.78);
                x = nx;
                v = nv;
            }
            (x, v)
        };

        let (x60_early, v60_early) = sim(60, 0.25);
        let (x520_early, v520_early) = sim(520, 0.25);
        let (x1000_early, v1000_early) = sim(1000, 0.25);
        assert!((x60_early - x520_early).abs() < 1e-3);
        assert!((x520_early - x1000_early).abs() < 1e-3);
        assert!((v520_early - v1000_early).abs() < 5e-3);
        assert!((v60_early - v520_early).abs() < 5e-3);

        let (x60_late, _) = sim(60, 0.60);
        let (x520_late, _) = sim(520, 0.60);
        assert!((x60_late - x520_late).abs() < 1e-3);
        assert!(x520_late > 0.95);
    }

    #[test]
    fn button_press_hold_latches_for_300ms() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("test_hold_btn");
        let fresh_id = egui::Id::new("test_fresh_btn");
        assert!(!button_press_hold(&ctx, fresh_id, false, false));
        assert!(button_press_hold(&ctx, id, false, true));
        assert!(button_press_hold(&ctx, id, false, false));
        assert!(!button_press_hold(&ctx, fresh_id, false, false));
    }
}
