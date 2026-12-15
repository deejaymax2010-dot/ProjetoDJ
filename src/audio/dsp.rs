use std::f32::consts::FRAC_PI_2;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct BiquadFilter {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Default for BiquadFilter {
    fn default() -> Self {
        Self::identity()
    }
}

impl BiquadFilter {
    pub fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[allow(dead_code)]
    pub fn reset_state(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn set_coeffs(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        let inv_a0 = 1.0 / a0;
        self.b0 = b0 * inv_a0;
        self.b1 = b1 * inv_a0;
        self.b2 = b2 * inv_a0;
        self.a1 = a1 * inv_a0;
        self.a2 = a2 * inv_a0;
    }

    pub fn update_low_shelf(&mut self, sample_rate: f64, freq_hz: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * 0.5 * std::f64::consts::SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    pub fn update_peaking(&mut self, sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q.max(0.1));

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    pub fn update_high_shelf(&mut self, sample_rate: f64, freq_hz: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * 0.5 * std::f64::consts::SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    #[inline]
    pub fn process(&mut self, input: f32) -> f32 {
        let x = input as f64;
        let y = self.b0 * x + self.z1;
        let mut z1 = self.b1 * x - self.a1 * y + self.z2;
        let mut z2 = self.b2 * x - self.a2 * y;
        if z1.abs() < 1e-24 {
            z1 = 0.0;
        }
        if z2.abs() < 1e-24 {
            z2 = 0.0;
        }
        self.z1 = z1;
        self.z2 = z2;
        y as f32
    }
}

pub struct ThreeBandEq {
    sample_rate: f64,
    low_db: f32,
    mid_db: f32,
    high_db: f32,
    low_l: BiquadFilter,
    low_r: BiquadFilter,
    mid_l: BiquadFilter,
    mid_r: BiquadFilter,
    high_l: BiquadFilter,
    high_r: BiquadFilter,
}

impl ThreeBandEq {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(32_000) as f64,
            low_db: 0.0,
            mid_db: 0.0,
            high_db: 0.0,
            low_l: BiquadFilter::identity(),
            low_r: BiquadFilter::identity(),
            mid_l: BiquadFilter::identity(),
            mid_r: BiquadFilter::identity(),
            high_l: BiquadFilter::identity(),
            high_r: BiquadFilter::identity(),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000) as f64;
        if (sr - self.sample_rate).abs() > 1.0 {
            self.sample_rate = sr;
            self.recompute_all();
        }
    }

    #[allow(dead_code)]
    pub fn reset_state(&mut self) {
        self.low_l.reset_state();
        self.low_r.reset_state();
        self.mid_l.reset_state();
        self.mid_r.reset_state();
        self.high_l.reset_state();
        self.high_r.reset_state();
    }

    fn effective_db(db: f32) -> f64 {
        let clamped = db.clamp(-24.0, 12.0);
        if clamped <= -23.5 {
            -42.0
        } else {
            clamped as f64
        }
    }

    fn recompute_all(&mut self) {
        let l = Self::effective_db(self.low_db);
        let m = Self::effective_db(self.mid_db);
        let h = Self::effective_db(self.high_db);
        self.low_l.update_low_shelf(self.sample_rate, 250.0, l);
        self.low_r.update_low_shelf(self.sample_rate, 250.0, l);
        self.mid_l.update_peaking(self.sample_rate, 1000.0, 0.7, m);
        self.mid_r.update_peaking(self.sample_rate, 1000.0, 0.7, m);
        self.high_l.update_high_shelf(self.sample_rate, 4000.0, h);
        self.high_r.update_high_shelf(self.sample_rate, 4000.0, h);
    }

    #[inline]
    pub fn set_gains(&mut self, low_db: f32, mid_db: f32, high_db: f32) {
        if (low_db - self.low_db).abs() > 0.02 {
            self.low_db = low_db;
            let db = Self::effective_db(low_db);
            self.low_l.update_low_shelf(self.sample_rate, 250.0, db);
            self.low_r.update_low_shelf(self.sample_rate, 250.0, db);
        }
        if (mid_db - self.mid_db).abs() > 0.02 {
            self.mid_db = mid_db;
            let db = Self::effective_db(mid_db);
            self.mid_l.update_peaking(self.sample_rate, 1000.0, 0.7, db);
            self.mid_r.update_peaking(self.sample_rate, 1000.0, 0.7, db);
        }
        if (high_db - self.high_db).abs() > 0.02 {
            self.high_db = high_db;
            let db = Self::effective_db(high_db);
            self.high_l.update_high_shelf(self.sample_rate, 4000.0, db);
            self.high_r.update_high_shelf(self.sample_rate, 4000.0, db);
        }
    }

    #[inline]
    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        if self.low_db.abs() < 0.05 && self.mid_db.abs() < 0.05 && self.high_db.abs() < 0.05 {
            return (left, right);
        }
        let l1 = self.low_l.process(left);
        let l2 = self.mid_l.process(l1);
        let l3 = self.high_l.process(l2);

        let r1 = self.low_r.process(right);
        let r2 = self.mid_r.process(r1);
        let r3 = self.high_r.process(r2);
        (l3, r3)
    }
}

/// Crossfader de potência constante: -1.0 = Deck A 100%, +1.0 = Deck B 100%.
#[inline]
pub fn equal_power_crossfade(pos: f32) -> (f32, f32) {
    let t = (pos.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let angle = t * FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Limiter suave para evitar clipagem digital ao somar dois decks.
#[inline]
pub fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let ax = x.abs();
    if ax <= 0.85 {
        x
    } else {
        let over = (ax - 0.85) / 0.14;
        x.signum() * (0.85 + 0.14 * over.tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_equal_power_crossfade() {
        let (ga, gb) = equal_power_crossfade(-1.0);
        assert!((ga - 1.0).abs() < 1e-5);
        assert!(gb.abs() < 1e-5);

        let (ga, gb) = equal_power_crossfade(0.0);
        assert!(((ga * ga + gb * gb) - 1.0).abs() < 1e-5);
        assert!((ga - gb).abs() < 1e-5);

        let (ga, gb) = equal_power_crossfade(1.0);
        assert!(ga.abs() < 1e-5);
        assert!((gb - 1.0).abs() < 1e-5);
    }

    #[test]
    fn test_soft_limit_bounds() {
        assert!((soft_limit(0.5) - 0.5).abs() < 1e-6);
        assert!(soft_limit(2.5) < 1.0);
        assert!(soft_limit(-3.0) > -1.0);
        assert_eq!(soft_limit(f32::NAN), 0.0);
    }

    #[test]
    fn test_three_band_eq_unity_and_cut() {
        let mut eq = ThreeBandEq::new(48_000);
        let (l, r) = eq.process_frame(0.42, -0.31);
        assert!((l - 0.42).abs() < 1e-6);
        assert!((r + 0.31).abs() < 1e-6);

        // Attenuate low frequencies on an 80 Hz sine wave
        eq.set_gains(-24.0, 0.0, 0.0);
        let mut rms_out = 0.0f64;
        let sr = 48_000.0;
        for i in 0..4800 {
            let s = (std::f64::consts::TAU * 80.0 * i as f64 / sr).sin() as f32;
            let (ol, _) = eq.process_frame(s, s);
            if i >= 2400 {
                rms_out += (ol as f64) * (ol as f64);
            }
        }
        rms_out = (rms_out / 2400.0).sqrt();
        // -42 dB cut at 80 Hz should strongly reduce RMS below 0.1
        assert!(rms_out < 0.15, "rms_out was {rms_out}");
    }
}
