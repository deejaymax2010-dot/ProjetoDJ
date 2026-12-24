use std::f32::consts::PI;

const FFT_SIZE: usize = 1024;
const HOP_SIZE: usize = 256; // 75% overlap for smooth Hann COLA reconstruction
const HALF_BINS: usize = FFT_SIZE / 2 + 1;
// Hann window 75% overlap-add gain: sum_{m=0..3} hann^2(n + m*H) = 1.5
const OLA_NORM: f32 = 1.0 / 1.5;

#[derive(Clone, Copy, Default)]
struct Complex {
    re: f32,
    im: f32,
}

impl Complex {
    #[inline]
    fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
}

/// Precomputed radix-2 Cooley-Tukey FFT tables for `FFT_SIZE = 1024`.
struct Fft1024 {
    bitrev: [usize; FFT_SIZE],
    twiddle_fwd: [Complex; FFT_SIZE / 2],
    twiddle_inv: [Complex; FFT_SIZE / 2],
    hann: [f32; FFT_SIZE],
}

impl Fft1024 {
    fn new() -> Self {
        let mut bitrev = [0usize; FFT_SIZE];
        let bits = FFT_SIZE.trailing_zeros();
        for (i, slot) in bitrev.iter_mut().enumerate() {
            *slot = i.reverse_bits() >> (usize::BITS - bits);
        }

        let mut twiddle_fwd = [Complex::default(); FFT_SIZE / 2];
        let mut twiddle_inv = [Complex::default(); FFT_SIZE / 2];
        for k in 0..(FFT_SIZE / 2) {
            let angle = 2.0 * PI * (k as f32) / (FFT_SIZE as f32);
            let (s, c) = angle.sin_cos();
            twiddle_fwd[k] = Complex::new(c, -s);
            twiddle_inv[k] = Complex::new(c, s);
        }

        let mut hann = [0.0f32; FFT_SIZE];
        for (i, w) in hann.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * (i as f32) / (FFT_SIZE as f32)).cos());
        }

        Self {
            bitrev,
            twiddle_fwd,
            twiddle_inv,
            hann,
        }
    }

    fn transform(&self, buf: &mut [Complex; FFT_SIZE], inverse: bool) {
        for (i, &j) in self.bitrev.iter().enumerate() {
            if i < j {
                buf.swap(i, j);
            }
        }

        let twiddles = if inverse {
            &self.twiddle_inv
        } else {
            &self.twiddle_fwd
        };

        let mut len = 2;
        while len <= FFT_SIZE {
            let half = len / 2;
            let step = FFT_SIZE / len;
            let mut start = 0;
            while start < FFT_SIZE {
                for j in 0..half {
                    let w = twiddles[j * step];
                    let u = buf[start + j];
                    let v = buf[start + j + half];
                    let t_re = v.re * w.re - v.im * w.im;
                    let t_im = v.re * w.im + v.im * w.re;
                    buf[start + j] = Complex::new(u.re + t_re, u.im + t_im);
                    buf[start + j + half] = Complex::new(u.re - t_re, u.im - t_im);
                }
                start += len;
            }
            len <<= 1;
        }

        if inverse {
            let inv_n = 1.0 / (FFT_SIZE as f32);
            for x in buf.iter_mut() {
                x.re *= inv_n;
                x.im *= inv_n;
            }
        }
    }
}

struct MonoFormantChannel {
    in_ring: [f32; FFT_SIZE],
    out_acc: [f32; FFT_SIZE],
    out_ready: [f32; HOP_SIZE],
    hop_pos: usize,
    spec: [Complex; FFT_SIZE],
    ceps: [Complex; FFT_SIZE],
    env_orig: [f32; HALF_BINS],
}

impl MonoFormantChannel {
    fn new() -> Self {
        Self {
            in_ring: [0.0; FFT_SIZE],
            out_acc: [0.0; FFT_SIZE],
            out_ready: [0.0; HOP_SIZE],
            hop_pos: 0,
            spec: [Complex::default(); FFT_SIZE],
            ceps: [Complex::default(); FFT_SIZE],
            env_orig: [0.0; HALF_BINS],
        }
    }

    fn reset(&mut self) {
        self.in_ring.fill(0.0);
        self.out_acc.fill(0.0);
        self.out_ready.fill(0.0);
        self.hop_pos = 0;
    }

    fn process_hop(&mut self, fft: &Fft1024, formant_ratio: f32, sample_rate: u32) {
        // 1. Window input frame and compute forward FFT
        for i in 0..FFT_SIZE {
            self.spec[i] = Complex::new(self.in_ring[i] * fft.hann[i], 0.0);
        }
        fft.transform(&mut self.spec, false);

        // 2. Log-magnitude spectrum (symmetric for real cepstrum)
        const EPS: f32 = 1e-6;
        for k in 0..HALF_BINS {
            let mag = (self.spec[k].re * self.spec[k].re + self.spec[k].im * self.spec[k].im)
                .sqrt()
                .max(EPS);
            let log_mag = mag.ln();
            self.ceps[k] = Complex::new(log_mag, 0.0);
            if k > 0 && k < FFT_SIZE / 2 {
                self.ceps[FFT_SIZE - k] = Complex::new(log_mag, 0.0);
            }
        }

        // 3. Inverse FFT -> Real cepstrum, then smooth low-quefrency lifter to extract
        // vocal/instrument formant envelope independent of pitch harmonics.
        fft.transform(&mut self.ceps, true);

        let sr_scale = (sample_rate as f32 / 44_100.0).clamp(0.7, 4.0);
        let lifter_cutoff = ((34.0 * sr_scale).round() as usize).clamp(18, 96);
        let lifter_taper = 8usize;

        for q in 1..HALF_BINS {
            let w = if q <= lifter_cutoff {
                1.0
            } else if q < lifter_cutoff + lifter_taper {
                let t = (q - lifter_cutoff) as f32 / (lifter_taper as f32);
                0.5 * (1.0 + (PI * t).cos())
            } else {
                0.0
            };
            self.ceps[q].re *= w;
            self.ceps[q].im = 0.0;
            if q < FFT_SIZE / 2 {
                self.ceps[FFT_SIZE - q].re *= w;
                self.ceps[FFT_SIZE - q].im = 0.0;
            }
        }
        self.ceps[0].im = 0.0;

        // 4. Forward FFT of liftered cepstrum -> smooth log-spectral envelope E_orig[k]
        fft.transform(&mut self.ceps, false);
        for k in 0..HALF_BINS {
            self.env_orig[k] = self.ceps[k].re;
        }

        // 5. Warp spectral envelope by `formant_ratio = 2^(formant_semitones / 12)`
        // At bin `k`, desired envelope comes from `src_bin = k / formant_ratio`:
        // - negative formant shift (ratio < 1): pulls higher-frequency envelope DOWN (de-chipmunk)
        // - positive formant shift (ratio > 1): pushes lower-frequency envelope UP
        let inv_ratio = 1.0 / formant_ratio.clamp(0.5, 2.0);
        let bin_hz = (sample_rate as f32) / (FFT_SIZE as f32);
        let max_bin_f = (HALF_BINS - 1) as f32;

        for k in 1..(HALF_BINS - 1) {
            let freq = (k as f32) * bin_hz;
            // Gentle taper below 80 Hz and above 14 kHz to keep sub-bass & air clean
            let band_weight = if freq < 80.0 {
                ((freq - 30.0) / 50.0).clamp(0.0, 1.0)
            } else if freq > 14_000.0 {
                (1.0 - (freq - 14_000.0) / 4_000.0).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let src_k = (k as f32) * inv_ratio;
            let env_target = if src_k >= max_bin_f {
                self.env_orig[HALF_BINS - 1]
            } else {
                let i0 = src_k.floor() as usize;
                let i1 = (i0 + 1).min(HALF_BINS - 1);
                let frac = src_k - (i0 as f32);
                self.env_orig[i0] * (1.0 - frac) + self.env_orig[i1] * frac
            };

            let log_gain = ((env_target - self.env_orig[k]) * band_weight).clamp(-2.2, 2.2);
            let gain = log_gain.exp();
            self.spec[k].re *= gain;
            self.spec[k].im *= gain;
            self.spec[FFT_SIZE - k].re *= gain;
            self.spec[FFT_SIZE - k].im *= gain;
        }

        // 6. Inverse FFT -> Window -> Overlap-Add
        fft.transform(&mut self.spec, true);
        for i in 0..FFT_SIZE {
            self.out_acc[i] += self.spec[i].re * fft.hann[i] * OLA_NORM;
        }

        // Emit HOP_SIZE finished samples and shift buffers left
        self.out_ready.copy_from_slice(&self.out_acc[..HOP_SIZE]);
        self.out_acc.copy_within(HOP_SIZE..FFT_SIZE, 0);
        self.out_acc[(FFT_SIZE - HOP_SIZE)..].fill(0.0);
        self.in_ring.copy_within(HOP_SIZE..FFT_SIZE, 0);
    }

    #[inline]
    fn process_sample(&mut self, x: f32, fft: &Fft1024, formant_ratio: f32, sample_rate: u32) -> f32 {
        let out = self.out_ready[self.hop_pos];
        self.in_ring[FFT_SIZE - HOP_SIZE + self.hop_pos] = x;
        self.hop_pos += 1;
        if self.hop_pos >= HOP_SIZE {
            self.hop_pos = 0;
            self.process_hop(fft, formant_ratio, sample_rate);
        }
        out
    }
}

const CROSSFADE_SAMPLES: f32 = 512.0;

/// Real-time stereo cepstral formant shifter with zero-overhead bypass when
/// `formant_semitones` is near `0.0` and smooth dry/wet crossfading on transitions.
pub struct StereoFormantShifter {
    fft: Fft1024,
    left: MonoFormantChannel,
    right: MonoFormantChannel,
    was_active: bool,
    wet_mix: f32,
    warmup_remaining: usize,
    last_ratio: f32,
}

impl StereoFormantShifter {
    pub fn new() -> Self {
        Self {
            fft: Fft1024::new(),
            left: MonoFormantChannel::new(),
            right: MonoFormantChannel::new(),
            was_active: false,
            wet_mix: 0.0,
            warmup_remaining: 0,
            last_ratio: 1.0,
        }
    }

    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
        self.was_active = false;
        self.wet_mix = 0.0;
        self.warmup_remaining = 0;
        self.last_ratio = 1.0;
    }

    pub fn process_interleaved(
        &mut self,
        interleaved: &mut [f32],
        formant_semitones: f32,
        sample_rate: u32,
    ) {
        let want_active = formant_semitones.abs() >= 0.05;
        if !want_active && !self.was_active {
            return;
        }

        if want_active {
            self.last_ratio = 2.0_f32.powf(formant_semitones.clamp(-12.0, 12.0) / 12.0);
            if !self.was_active {
                self.was_active = true;
                self.warmup_remaining = FFT_SIZE;
                self.wet_mix = 0.0;
            }
        }

        let mix_step = 1.0 / CROSSFADE_SAMPLES;
        for frame in interleaved.as_chunks_mut::<2>().0 {
            let dry_l = frame[0];
            let dry_r = frame[1];
            let wet_l = self
                .left
                .process_sample(dry_l, &self.fft, self.last_ratio, sample_rate);
            let wet_r = self
                .right
                .process_sample(dry_r, &self.fft, self.last_ratio, sample_rate);

            if want_active {
                if self.warmup_remaining > 0 {
                    self.warmup_remaining -= 1;
                } else {
                    self.wet_mix = (self.wet_mix + mix_step).min(1.0);
                    let w = self.wet_mix;
                    frame[0] = dry_l * (1.0 - w) + wet_l * w;
                    frame[1] = dry_r * (1.0 - w) + wet_r * w;
                }
            } else if self.wet_mix > 0.0 {
                self.wet_mix = (self.wet_mix - mix_step).max(0.0);
                let w = self.wet_mix;
                frame[0] = dry_l * (1.0 - w) + wet_l * w;
                frame[1] = dry_r * (1.0 - w) + wet_r * w;
            }
        }

        if !want_active && self.wet_mix <= 0.0 {
            self.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fft_roundtrip() {
        let fft = Fft1024::new();
        let mut buf = [Complex::default(); FFT_SIZE];
        let mut orig = [0.0f32; FFT_SIZE];
        for i in 0..FFT_SIZE {
            let v = (2.0 * PI * 7.0 * i as f32 / FFT_SIZE as f32).sin()
                + 0.35 * (2.0 * PI * 23.0 * i as f32 / FFT_SIZE as f32).cos();
            orig[i] = v;
            buf[i] = Complex::new(v, 0.0);
        }
        fft.transform(&mut buf, false);
        fft.transform(&mut buf, true);
        for i in 0..FFT_SIZE {
            assert!(
                (buf[i].re - orig[i]).abs() < 1e-4,
                "FFT mismatch at {i}: {} vs {}",
                buf[i].re,
                orig[i]
            );
        }
    }

    #[test]
    fn test_formant_bypass_is_bit_exact() {
        let mut shifter = StereoFormantShifter::new();
        let mut samples = vec![0.25f32, -0.5, 0.75, -0.125];
        let expected = samples.clone();
        shifter.process_interleaved(&mut samples, 0.0, 44_100);
        assert_eq!(samples, expected);
    }

    #[test]
    fn test_formant_shift_stays_finite_and_bounded() {
        let mut shifter = StereoFormantShifter::new();
        let sr = 44_100u32;
        let frames = 4096usize;
        let mut buf = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            let s = 0.4 * (2.0 * PI * 440.0 * t).sin() + 0.25 * (2.0 * PI * 1200.0 * t).sin();
            buf.push(s);
            buf.push(s);
        }
        shifter.process_interleaved(&mut buf, -2.0, sr);
        let tail = &buf[2048..];
        let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(tail.iter().all(|x| x.is_finite()));
        assert!(rms > 0.05 && rms < 2.0, "Unexpected RMS: {rms}");
    }

    #[test]
    fn test_formant_toggle_has_no_silence_drop() {
        let mut shifter = StereoFormantShifter::new();
        let sr = 44_100u32;
        let block_frames = 256usize;
        let make_block = |offset: usize| {
            let mut buf = Vec::with_capacity(block_frames * 2);
            for i in 0..block_frames {
                let t = (offset + i) as f32 / sr as f32;
                let s = 0.4 * (2.0 * PI * 440.0 * t).sin() + 0.25 * (2.0 * PI * 1200.0 * t).sin();
                buf.push(s);
                buf.push(s);
            }
            buf
        };

        let stages = [(0.0f32, 8usize), (-2.0f32, 16usize), (0.0f32, 16usize)];
        let mut frame_offset = 0usize;
        for (semitones, blocks) in stages {
            for b in 0..blocks {
                let mut buf = make_block(frame_offset);
                frame_offset += block_frames;
                shifter.process_interleaved(&mut buf, semitones, sr);
                assert!(buf.iter().all(|x| x.is_finite()));
                let rms = (buf.iter().map(|x| x * x).sum::<f32>() / buf.len() as f32).sqrt();
                assert!(
                    rms > 0.05,
                    "Silence drop detected at semitones={semitones}, block={b}, rms={rms}"
                );
            }
        }
    }
}
