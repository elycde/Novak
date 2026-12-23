#[inline]
pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

#[inline]
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let f = -2.0 * t + 2.0;
        1.0 - (f * f * f) * 0.5
    }
}

#[inline]
pub fn ease_in_out_quart(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        8.0 * t * t * t * t
    } else {
        let f = -2.0 * t + 2.0;
        1.0 - (f * f * f * f) * 0.5
    }
}

#[inline]
pub fn ease_out_back(t: f32, overshoot: f32) -> f32 {
    let t = clamp01(t);
    let c3 = overshoot + 1.0;
    let p = t - 1.0;
    1.0 + c3 * p * p * p + overshoot * p * p
}

#[inline]
pub fn spring_lerp(current: f32, target: f32, speed: f32, dt: f32) -> f32 {
    let alpha = 1.0 - (-speed * dt.max(0.0)).exp();
    current + (target - current) * clamp01(alpha)
}

#[inline]
pub fn stagger_alpha(elapsed: f32, delay: f32, duration: f32) -> f32 {
    if elapsed <= delay {
        0.0
    } else {
        ease_out_cubic(clamp01((elapsed - delay) / duration))
    }
}
