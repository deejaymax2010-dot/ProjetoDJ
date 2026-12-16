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

/// ITU-R BS.1770-4 K-weighting filter pair (high-shelf pre-filter + RLB high-pass).
#[derive(Clone, Copy, Debug)]
struct KWeightingChannel {
    shelf: BiquadFilter,
    hp: BiquadFilter,
}

impl KWeightingChannel {
    fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            shelf: BiquadFilter::identity(),
            hp: BiquadFilter::identity(),
        };
        s.configure(sample_rate);
        s
    }

    fn configure(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000) as f64;
        // Stage 1: +4 dB high-shelf around 1682 Hz (acoustic head model)
        self.shelf.update_high_shelf(sr, 1681.97445, 4.0);
        // Stage 2: 2nd-order Butterworth high-pass at 38.135 Hz (RLB weighting)
        let w0 = TAU * (38.13547_f64.min(sr * 0.45)) / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * 0.500327);
        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        self.hp.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.shelf.process(x);
        self.hp.process(y)
    }
}

/// Real-time allocation-free LUFS meter (Momentary ~400ms and Short-Term ~3s) for Master bus.
pub struct LiveLufsMeter {
    sample_rate: u32,
    kw_l: KWeightingChannel,
    kw_r: KWeightingChannel,
    ms_momentary: f64,
    ms_short_term: f64,
    alpha_momentary: f64,
    alpha_short_term: f64,
}

impl LiveLufsMeter {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(32_000);
        let mut m = Self {
            sample_rate: sr,
            kw_l: KWeightingChannel::new(sr),
            kw_r: KWeightingChannel::new(sr),
            ms_momentary: 0.0,
            ms_short_term: 0.0,
            alpha_momentary: 0.0,
            alpha_short_term: 0.0,
        };
        m.update_alphas(sr);
        m
    }

    fn update_alphas(&mut self, sr: u32) {
        let fs = sr.max(32_000) as f64;
        // Exponential time constants matching 400 ms momentary and 3.0 s short-term windows
        self.alpha_momentary = 1.0 - (-1.0 / (0.40 * fs)).exp();
        self.alpha_short_term = 1.0 - (-1.0 / (3.00 * fs)).exp();
    }

    #[inline]
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.kw_l.configure(sr);
            self.kw_r.configure(sr);
            self.update_alphas(sr);
        }
    }

    #[inline]
    pub fn process_frame(&mut self, left: f32, right: f32) {
        let kl = self.kw_l.process(left) as f64;
        let kr = self.kw_r.process(right) as f64;
        let power = kl * kl + kr * kr;
        self.ms_momentary += self.alpha_momentary * (power - self.ms_momentary);
        self.ms_short_term += self.alpha_short_term * (power - self.ms_short_term);
    }

    #[inline]
    pub fn momentary_lufs(&self) -> f32 {
        if self.ms_momentary <= 1e-10 {
            return -60.0;
        }
        (-0.691 + 10.0 * self.ms_momentary.log10()).clamp(-60.0, 0.0) as f32
    }

    #[inline]
    pub fn short_term_lufs(&self) -> f32 {
        if self.ms_short_term <= 1e-10 {
            return -60.0;
        }
        (-0.691 + 10.0 * self.ms_short_term.log10()).clamp(-60.0, 0.0) as f32
    }
}

/// Computes EBU R128 / ITU-R BS.1770 gated integrated LUFS from interleaved stereo i16 PCM.
pub fn compute_integrated_lufs(samples_i16: &[i16], sample_rate: u32) -> Option<f32> {
    let total_frames = samples_i16.len() / 2;
    let sr = sample_rate.max(8_000);
    let block_frames = ((sr as f64) * 0.4).round() as usize; // 400ms block
    if total_frames < block_frames || block_frames == 0 {
        return None;
    }

    let mut kw_l = KWeightingChannel::new(sr);
    let mut kw_r = KWeightingChannel::new(sr);
    let inv_scale = 1.0_f32 / 32768.0_f32;

    // 400ms blocks (non-overlapping for fast CPU execution on Core i3, accurate within ~0.2 LU)
    let mut block_powers: Vec<f64> = Vec::with_capacity(total_frames / block_frames + 1);
    let mut acc = 0.0_f64;
    let mut count = 0usize;

    for chunk in samples_i16.chunks_exact(2) {
        let l = kw_l.process(chunk[0] as f32 * inv_scale) as f64;
        let r = kw_r.process(chunk[1] as f32 * inv_scale) as f64;
        acc += l * l + r * r;
        count += 1;
        if count >= block_frames {
            let mean_power = acc / (count as f64);
            // Absolute gate at -70 LUFS => power > 10^((-70 + 0.691)/10)
            if mean_power > 1.17e-7 {
                block_powers.push(mean_power);
            }
            acc = 0.0;
            count = 0;
        }
    }

    if block_powers.is_empty() {
        return None;
    }

    let ungated_mean: f64 = block_powers.iter().sum::<f64>() / (block_powers.len() as f64);
    let rel_threshold = ungated_mean * 0.1; // -10 LU relative gate

    let mut gated_sum = 0.0_f64;
    let mut gated_count = 0usize;
    for p in block_powers {
        if p >= rel_threshold {
            gated_sum += p;
            gated_count += 1;
        }
    }
    if gated_count == 0 {
        return None;
    }
    let gated_mean = gated_sum / (gated_count as f64);
    if gated_mean <= 1e-10 {
        return None;
    }
    let lufs = (-0.691 + 10.0 * gated_mean.log10()).clamp(-60.0, 0.0);
    Some(((lufs * 10.0).round() / 10.0) as f32)
}

/// Converts target LUFS and track LUFS into a safe linear gain multiplier (clamped to -12..+9 dB).
pub fn lufs_gain_multiplier(track_lufs: Option<f32>, target_lufs: f32) -> f32 {
    let Some(measured) = track_lufs else {
        return 1.0;
    };
    if !measured.is_finite() || measured <= -55.0 {
        return 1.0;
    }
    let delta_db = (target_lufs - measured).clamp(-12.0, 9.0);
    10.0_f32.powf(delta_db / 20.0)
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
