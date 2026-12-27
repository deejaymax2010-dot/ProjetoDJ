//! Módulo DSP nativo `no-alloc` para o Mini Mix (Behringer FLOW 8) e efeitos dos Decks.
//!
//! Usa apenas `std` para permanecer ultraleve em notebooks Core i3 e permitir testes unitários
//! diretos via `rustc --edition 2024 --test`.

use serde::{Deserialize, Serialize};
use std::f64::consts::{SQRT_2, TAU};

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    if !db.is_finite() || db <= -59.5 {
        return 0.0;
    }
    10.0_f32.powf(db.clamp(-60.0, 24.0) / 20.0)
}

#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    if !lin.is_finite() || lin <= 1e-6 {
        return -120.0;
    }
    20.0 * lin.log10()
}

/// Filtro biquad TDF-II em `f64` com flush de denormais e cálculo exato de magnitude em dB.
#[derive(Clone, Copy, Debug)]
pub struct BiquadEx {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Default for BiquadEx {
    fn default() -> Self {
        Self::identity()
    }
}

impl BiquadEx {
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

    #[inline]
    pub fn reset_state(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn set_coeffs(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        if a0.abs() < 1e-18 || !a0.is_finite() {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let inv = 1.0 / a0;
        self.b0 = b0 * inv;
        self.b1 = b1 * inv;
        self.b2 = b2 * inv;
        self.a1 = a1 * inv;
        self.a2 = a2 * inv;
    }

    pub fn update_low_shelf(&mut self, sample_rate: f64, freq_hz: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz.clamp(15.0, sample_rate * 0.46) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * 0.5 * SQRT_2;
        let t = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + t);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - t);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + t;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - t;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    pub fn update_peaking(&mut self, sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz.clamp(15.0, sample_rate * 0.46) / sample_rate;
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
        let w0 = TAU * freq_hz.clamp(15.0, sample_rate * 0.46) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * 0.5 * SQRT_2;
        let t = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + t);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - t);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + t;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - t;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    pub fn update_high_pass(&mut self, sample_rate: f64, freq_hz: f64, q: f64) {
        if sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let w0 = TAU * freq_hz.clamp(15.0, sample_rate * 0.46) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q.max(0.1));

        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    pub fn update_low_pass(&mut self, sample_rate: f64, freq_hz: f64, q: f64) {
        if sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let w0 = TAU * freq_hz.clamp(20.0, sample_rate * 0.46) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q.max(0.1));

        let b0 = (1.0 - cos_w0) * 0.5;
        let b1 = 1.0 - cos_w0;
        let b2 = (1.0 - cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    #[allow(dead_code)]
    pub fn update_band_pass(&mut self, sample_rate: f64, freq_hz: f64, q: f64) {
        if sample_rate <= 0.0 {
            self.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            return;
        }
        let w0 = TAU * freq_hz.clamp(20.0, sample_rate * 0.46) / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q.max(0.1));

        let b0 = alpha;
        let b1 = 0.0;
        let b2 = -alpha;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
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
        if y.is_finite() { y as f32 } else { 0.0 }
    }

    /// Calcula a resposta de amplitude `|H(e^{jω})|` em dB para exibição visual da curva de EQ.
    pub fn magnitude_db(&self, freq_hz: f64, sample_rate: f64) -> f32 {
        if sample_rate <= 0.0 {
            return 0.0;
        }
        let w = TAU * freq_hz.clamp(10.0, sample_rate * 0.49) / sample_rate;
        let c1 = w.cos();
        let s1 = -w.sin();
        let c2 = (2.0 * w).cos();
        let s2 = -(2.0 * w).sin();

        let num_r = self.b0 + self.b1 * c1 + self.b2 * c2;
        let num_i = self.b1 * s1 + self.b2 * s2;
        let den_r = 1.0 + self.a1 * c1 + self.a2 * c2;
        let den_i = self.a1 * s1 + self.a2 * s2;

        let num_sq = num_r * num_r + num_i * num_i;
        let den_sq = (den_r * den_r + den_i * den_i).max(1e-24);
        let mag = (num_sq / den_sq).sqrt().max(1e-6);
        (20.0 * mag.log10()).clamp(-48.0, 24.0) as f32
    }
}

/// EQ Paramétrico de 4 bandas + HPF Low-Cut por canal.
pub struct ChannelEq4Band {
    sample_rate: f64,
    hpf_enabled: bool,
    hpf_hz: f32,
    low_db: f32,
    low_mid_db: f32,
    high_mid_db: f32,
    high_db: f32,
    hpf_l: BiquadEx,
    hpf_r: BiquadEx,
    low_l: BiquadEx,
    low_r: BiquadEx,
    lm_l: BiquadEx,
    lm_r: BiquadEx,
    hm_l: BiquadEx,
    hm_r: BiquadEx,
    hi_l: BiquadEx,
    hi_r: BiquadEx,
}

impl ChannelEq4Band {
    pub fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(32_000) as f64,
            hpf_enabled: false,
            hpf_hz: 80.0,
            low_db: 0.0,
            low_mid_db: 0.0,
            high_mid_db: 0.0,
            high_db: 0.0,
            hpf_l: BiquadEx::identity(),
            hpf_r: BiquadEx::identity(),
            low_l: BiquadEx::identity(),
            low_r: BiquadEx::identity(),
            lm_l: BiquadEx::identity(),
            lm_r: BiquadEx::identity(),
            hm_l: BiquadEx::identity(),
            hm_r: BiquadEx::identity(),
            hi_l: BiquadEx::identity(),
            hi_r: BiquadEx::identity(),
        };
        s.recompute_all();
        s
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000) as f64;
        if (sr - self.sample_rate).abs() > 1.0 {
            self.sample_rate = sr;
            self.recompute_all();
        }
    }

    pub fn reset_state(&mut self) {
        self.hpf_l.reset_state();
        self.hpf_r.reset_state();
        self.low_l.reset_state();
        self.low_r.reset_state();
        self.lm_l.reset_state();
        self.lm_r.reset_state();
        self.hm_l.reset_state();
        self.hm_r.reset_state();
        self.hi_l.reset_state();
        self.hi_r.reset_state();
    }

    fn recompute_all(&mut self) {
        if self.hpf_enabled {
            let hz = self.hpf_hz.clamp(40.0, 250.0) as f64;
            self.hpf_l.update_high_pass(self.sample_rate, hz, 0.707);
            self.hpf_r.update_high_pass(self.sample_rate, hz, 0.707);
        } else {
            self.hpf_l.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            self.hpf_r.set_coeffs(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        }
        self.low_l
            .update_low_shelf(self.sample_rate, 110.0, self.low_db.clamp(-18.0, 18.0) as f64);
        self.low_r
            .update_low_shelf(self.sample_rate, 110.0, self.low_db.clamp(-18.0, 18.0) as f64);
        self.lm_l.update_peaking(
            self.sample_rate,
            420.0,
            1.0,
            self.low_mid_db.clamp(-18.0, 18.0) as f64,
        );
        self.lm_r.update_peaking(
            self.sample_rate,
            420.0,
            1.0,
            self.low_mid_db.clamp(-18.0, 18.0) as f64,
        );
        self.hm_l.update_peaking(
            self.sample_rate,
            2400.0,
            1.1,
            self.high_mid_db.clamp(-18.0, 18.0) as f64,
        );
        self.hm_r.update_peaking(
            self.sample_rate,
            2400.0,
            1.1,
            self.high_mid_db.clamp(-18.0, 18.0) as f64,
        );
        self.hi_l.update_high_shelf(
            self.sample_rate,
            8000.0,
            self.high_db.clamp(-18.0, 18.0) as f64,
        );
        self.hi_r.update_high_shelf(
            self.sample_rate,
            8000.0,
            self.high_db.clamp(-18.0, 18.0) as f64,
        );
    }

    pub fn update(
        &mut self,
        hpf_enabled: bool,
        hpf_hz: f32,
        low_db: f32,
        low_mid_db: f32,
        high_mid_db: f32,
        high_db: f32,
    ) {
        let mut changed = false;
        if hpf_enabled != self.hpf_enabled || (hpf_hz - self.hpf_hz).abs() > 0.5 {
            self.hpf_enabled = hpf_enabled;
            self.hpf_hz = hpf_hz;
            changed = true;
        }
        if (low_db - self.low_db).abs() > 0.04 {
            self.low_db = low_db;
            changed = true;
        }
        if (low_mid_db - self.low_mid_db).abs() > 0.04 {
            self.low_mid_db = low_mid_db;
            changed = true;
        }
        if (high_mid_db - self.high_mid_db).abs() > 0.04 {
            self.high_mid_db = high_mid_db;
            changed = true;
        }
        if (high_db - self.high_db).abs() > 0.04 {
            self.high_db = high_db;
            changed = true;
        }
        if changed {
            self.recompute_all();
        }
    }

    #[inline]
    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let flat = !self.hpf_enabled
            && self.low_db.abs() < 0.05
            && self.low_mid_db.abs() < 0.05
            && self.high_mid_db.abs() < 0.05
            && self.high_db.abs() < 0.05;
        if flat {
            return (left, right);
        }
        let mut l = left;
        let mut r = right;
        if self.hpf_enabled {
            l = self.hpf_l.process(l);
            r = self.hpf_r.process(r);
        }
        l = self.low_l.process(l);
        l = self.lm_l.process(l);
        l = self.hm_l.process(l);
        l = self.hi_l.process(l);

        r = self.low_r.process(r);
        r = self.lm_r.process(r);
        r = self.hm_r.process(r);
        r = self.hi_r.process(r);
        (l, r)
    }
}

/// Calcula a resposta em dB apenas dos cortes corretivos Anti-Microfonia (Notch).
pub fn compute_afb_notch_db(freq_hz: f64, sample_rate: f64, notches: &[FeedbackNotch]) -> f32 {
    if notches.is_empty() || sample_rate <= 0.0 {
        return 0.0;
    }
    let mut b = BiquadEx::identity();
    let mut total = 0.0f32;
    for n in notches {
        b.update_peaking(
            sample_rate,
            n.freq_hz.clamp(80.0, 16_000.0) as f64,
            n.q.clamp(8.0, 40.0) as f64,
            n.depth_db.clamp(-24.0, -1.0) as f64,
        );
        total += b.magnitude_db(freq_hz, sample_rate);
    }
    total.clamp(-24.0, 24.0)
}

/// Calcula a resposta combinada do EQ de 4 bandas + HPF + Telefone em dB (para renderizar gráfico).
#[allow(clippy::too_many_arguments)]
pub fn compute_eq_curve_db(
    freq_hz: f64,
    sample_rate: f64,
    hpf_enabled: bool,
    hpf_hz: f32,
    low_db: f32,
    low_mid_db: f32,
    high_mid_db: f32,
    high_db: f32,
    phone_enabled: bool,
    phone_mode: TelephoneMode,
) -> f32 {
    let mut b = BiquadEx::identity();
    let mut total = 0.0f32;
    if hpf_enabled {
        b.update_high_pass(sample_rate, hpf_hz.clamp(40.0, 250.0) as f64, 0.707);
        total += b.magnitude_db(freq_hz, sample_rate);
    }
    b.update_low_shelf(sample_rate, 110.0, low_db.clamp(-18.0, 18.0) as f64);
    total += b.magnitude_db(freq_hz, sample_rate);
    b.update_peaking(sample_rate, 420.0, 1.0, low_mid_db.clamp(-18.0, 18.0) as f64);
    total += b.magnitude_db(freq_hz, sample_rate);
    b.update_peaking(sample_rate, 2400.0, 1.1, high_mid_db.clamp(-18.0, 18.0) as f64);
    total += b.magnitude_db(freq_hz, sample_rate);
    b.update_high_shelf(sample_rate, 8000.0, high_db.clamp(-18.0, 18.0) as f64);
    total += b.magnitude_db(freq_hz, sample_rate);

    if phone_enabled {
        let (hp_hz, lp_hz, nasal_hz, nasal_db) = phone_mode.params();
        b.update_high_pass(sample_rate, hp_hz, 0.707);
        total += 2.0 * b.magnitude_db(freq_hz, sample_rate);
        b.update_low_pass(sample_rate, lp_hz, 0.707);
        total += 2.0 * b.magnitude_db(freq_hz, sample_rate);
        b.update_peaking(sample_rate, nasal_hz, 1.5, nasal_db);
        total += b.magnitude_db(freq_hz, sample_rate);
    }
    total.clamp(-24.0, 24.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TelephoneMode {
    Telefone,
    RadioAm,
    Megafone,
}

impl TelephoneMode {
    pub fn params(self) -> (f64, f64, f64, f64) {
        match self {
            // (hpf_hz, lpf_hz, nasal_hz, nasal_db)
            Self::Telefone => (380.0, 3100.0, 1400.0, 6.0),
            Self::RadioAm => (460.0, 2500.0, 1250.0, 7.5),
            Self::Megafone => (540.0, 3800.0, 1800.0, 9.0),
        }
    }

    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Telefone => "Telefone",
            Self::RadioAm => "Rádio AM",
            Self::Megafone => "Megafone",
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Telefone => 0,
            Self::RadioAm => 1,
            Self::Megafone => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::RadioAm,
            2 => Self::Megafone,
            _ => Self::Telefone,
        }
    }
}

/// Efeito Voz de Telefone / Rádio / Megafone (HPF 24dB/oct + LPF 24dB/oct + realce nasal + drive suave).
pub struct TelephoneFx {
    sample_rate: f64,
    mode: TelephoneMode,
    hpf1_l: BiquadEx,
    hpf2_l: BiquadEx,
    lpf1_l: BiquadEx,
    lpf2_l: BiquadEx,
    nasal_l: BiquadEx,
    hpf1_r: BiquadEx,
    hpf2_r: BiquadEx,
    lpf1_r: BiquadEx,
    lpf2_r: BiquadEx,
    nasal_r: BiquadEx,
}

impl TelephoneFx {
    pub fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(32_000) as f64,
            mode: TelephoneMode::Telefone,
            hpf1_l: BiquadEx::identity(),
            hpf2_l: BiquadEx::identity(),
            lpf1_l: BiquadEx::identity(),
            lpf2_l: BiquadEx::identity(),
            nasal_l: BiquadEx::identity(),
            hpf1_r: BiquadEx::identity(),
            hpf2_r: BiquadEx::identity(),
            lpf1_r: BiquadEx::identity(),
            lpf2_r: BiquadEx::identity(),
            nasal_r: BiquadEx::identity(),
        };
        s.recompute();
        s
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000) as f64;
        if (sr - self.sample_rate).abs() > 1.0 {
            self.sample_rate = sr;
            self.recompute();
        }
    }

    pub fn reset_state(&mut self) {
        self.hpf1_l.reset_state();
        self.hpf2_l.reset_state();
        self.lpf1_l.reset_state();
        self.lpf2_l.reset_state();
        self.nasal_l.reset_state();
        self.hpf1_r.reset_state();
        self.hpf2_r.reset_state();
        self.lpf1_r.reset_state();
        self.lpf2_r.reset_state();
        self.nasal_r.reset_state();
    }

    fn recompute(&mut self) {
        let (hp, lp, nasal, nasal_db) = self.mode.params();
        self.hpf1_l.update_high_pass(self.sample_rate, hp, 0.707);
        self.hpf2_l.update_high_pass(self.sample_rate, hp, 0.707);
        self.lpf1_l.update_low_pass(self.sample_rate, lp, 0.707);
        self.lpf2_l.update_low_pass(self.sample_rate, lp, 0.707);
        self.nasal_l
            .update_peaking(self.sample_rate, nasal, 1.5, nasal_db);

        self.hpf1_r.update_high_pass(self.sample_rate, hp, 0.707);
        self.hpf2_r.update_high_pass(self.sample_rate, hp, 0.707);
        self.lpf1_r.update_low_pass(self.sample_rate, lp, 0.707);
        self.lpf2_r.update_low_pass(self.sample_rate, lp, 0.707);
        self.nasal_r
            .update_peaking(self.sample_rate, nasal, 1.5, nasal_db);
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        mode: TelephoneMode,
        drive: f32,
        mix: f32,
    ) -> (f32, f32) {
        if !enabled || mix <= 0.001 {
            return (left, right);
        }
        if mode != self.mode {
            self.mode = mode;
            self.recompute();
        }
        let wet_mix = mix.clamp(0.0, 1.0);
        let d_base = match mode {
            TelephoneMode::Telefone => 1.6,
            TelephoneMode::RadioAm => 2.5,
            TelephoneMode::Megafone => 3.8,
        };
        let drv = (1.0 + drive.clamp(0.0, 1.0) * d_base).max(1.0);
        let norm = 1.0 / drv.tanh().max(0.1);

        let mut wl = self.hpf1_l.process(left);
        wl = self.hpf2_l.process(wl);
        wl = self.lpf1_l.process(wl);
        wl = self.lpf2_l.process(wl);
        wl = self.nasal_l.process(wl);
        wl = (wl * drv).tanh() * norm * 0.92;

        let mut wr = self.hpf1_r.process(right);
        wr = self.hpf2_r.process(wr);
        wr = self.lpf1_r.process(wr);
        wr = self.lpf2_r.process(wr);
        wr = self.nasal_r.process(wr);
        wr = (wr * drv).tanh() * norm * 0.92;

        let dry = 1.0 - wet_mix;
        (left * dry + wl * wet_mix, right * dry + wr * wet_mix)
    }
}

/// Noise Gate com histerese para eliminar vazamento das caixas e ruído ambiente no microfone.
pub struct NoiseGate {
    sample_rate: f32,
    env: f32,
    gain: f32,
    open: bool,
}

impl NoiseGate {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(32_000) as f32,
            env: 0.0,
            gain: 1.0,
            open: false,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(32_000) as f32;
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 1.0;
        self.open = false;
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        thresh_db: f32,
    ) -> (f32, f32) {
        if !enabled {
            self.gain = 1.0;
            return (left, right);
        }
        let peak = left.abs().max(right.abs());
        let env_atk = (-1.0 / (0.002 * self.sample_rate)).exp();
        let env_rel = (-1.0 / (0.080 * self.sample_rate)).exp();
        let c = if peak > self.env { env_atk } else { env_rel };
        self.env = c * self.env + (1.0 - c) * peak;

        let open_th = db_to_lin(thresh_db.clamp(-70.0, -10.0));
        let close_th = open_th * 0.7; // ~3 dB de histerese
        if self.open {
            if self.env < close_th {
                self.open = false;
            }
        } else if self.env >= open_th {
            self.open = true;
        }

        let target = if self.open { 1.0 } else { 0.0 };
        let g_coeff = if target > self.gain {
            (-1.0 / (0.002 * self.sample_rate)).exp()
        } else {
            (-1.0 / (0.090 * self.sample_rate)).exp()
        };
        self.gain = g_coeff * self.gain + (1.0 - g_coeff) * target;
        (left * self.gain, right * self.gain)
    }
}

/// Compressor Vocal feed-forward com medidor de Gain Reduction (GR) em dB.
pub struct VocalCompressor {
    sample_rate: f32,
    env: f32,
    pub last_gr_db: f32,
}

impl VocalCompressor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(32_000) as f32,
            env: 0.0,
            last_gr_db: 0.0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(32_000) as f32;
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.last_gr_db = 0.0;
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        thresh_db: f32,
        ratio: f32,
        makeup_db: f32,
    ) -> (f32, f32) {
        if !enabled {
            self.last_gr_db = 0.0;
            return (left, right);
        }
        let peak = left.abs().max(right.abs());
        let atk = (-1.0 / (0.008 * self.sample_rate)).exp();
        let rel = (-1.0 / (0.110 * self.sample_rate)).exp();
        let c = if peak > self.env { atk } else { rel };
        self.env = c * self.env + (1.0 - c) * peak;

        let env_db = lin_to_db(self.env);
        let th = thresh_db.clamp(-40.0, 0.0);
        let r = ratio.clamp(1.0, 12.0);
        let gr_db = if env_db > th {
            (env_db - th) * (1.0 - 1.0 / r)
        } else {
            0.0
        };
        self.last_gr_db = gr_db;

        let gain = db_to_lin(makeup_db.clamp(0.0, 18.0) - gr_db);
        (left * gain, right * gain)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReverbType {
    Room,
    Hall,
    Plate,
    Arena,
}

impl ReverbType {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Room => 0,
            Self::Hall => 1,
            Self::Plate => 2,
            Self::Arena => 3,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Room,
            2 => Self::Plate,
            3 => Self::Arena,
            _ => Self::Hall,
        }
    }

    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Room => "Room",
            Self::Hall => "Hall",
            Self::Plate => "Plate",
            Self::Arena => "Arena",
        }
    }

    fn size_scale(self) -> f32 {
        match self {
            Self::Room => 0.62,
            Self::Hall => 1.0,
            Self::Plate => 0.80,
            Self::Arena => 1.32,
        }
    }
}

struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
    active_len: usize,
}

impl CombFilter {
    fn new(max_len: usize) -> Self {
        let len = max_len.max(64);
        Self {
            buf: vec![0.0; len],
            idx: 0,
            filter_store: 0.0,
            active_len: len,
        }
    }

    fn set_len(&mut self, len: usize) {
        self.active_len = len.clamp(16, self.buf.len());
        if self.idx >= self.active_len {
            self.idx = 0;
        }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - damp) + self.filter_store * damp;
        if self.filter_store.abs() < 1e-18 {
            self.filter_store = 0.0;
        }
        let next = input + self.filter_store * feedback;
        self.buf[self.idx] = if next.is_finite() { next } else { 0.0 };
        self.idx += 1;
        if self.idx >= self.active_len {
            self.idx = 0;
        }
        out
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
    active_len: usize,
}

impl AllpassFilter {
    fn new(max_len: usize) -> Self {
        let len = max_len.max(32);
        Self {
            buf: vec![0.0; len],
            idx: 0,
            active_len: len,
        }
    }

    fn set_len(&mut self, len: usize) {
        self.active_len = len.clamp(8, self.buf.len());
        if self.idx >= self.active_len {
            self.idx = 0;
        }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = buf_out - input;
        let next = input + buf_out * 0.5;
        self.buf[self.idx] = if next.is_finite() { next } else { 0.0 };
        self.idx += 1;
        if self.idx >= self.active_len {
            self.idx = 0;
        }
        out
    }
}

/// Reverb Estéreo Schroeder/Freeverb pré-alocado (zero alocações no callback).
pub struct StereoReverb {
    sample_rate: u32,
    room_type: ReverbType,
    pre_delay_buf: Vec<f32>,
    pre_delay_idx: usize,
    combs_l: [CombFilter; 4],
    combs_r: [CombFilter; 4],
    ap_l: [AllpassFilter; 2],
    ap_r: [AllpassFilter; 2],
}

const BASE_COMB_TUNINGS_48K: [usize; 4] = [1213, 1397, 1543, 1709];
const BASE_AP_TUNINGS_48K: [usize; 2] = [241, 607];
const STEREO_SPREAD_48K: usize = 25;

impl StereoReverb {
    pub fn new(sample_rate: u32) -> Self {
        // Dimensionado para até 96 kHz + escala Arena (1.32x) sem realocar no callback
        let scale_max = 2.0 * 1.4;
        let comb_max = |b: usize| ((b as f32 * scale_max) as usize) + 64;
        let ap_max = |b: usize| ((b as f32 * scale_max) as usize) + 64;
        let mut s = Self {
            sample_rate: sample_rate.max(32_000),
            room_type: ReverbType::Hall,
            pre_delay_buf: vec![0.0; (96_000.0_f32 * 0.09) as usize],
            pre_delay_idx: 0,
            combs_l: [
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[0])),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[1])),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[2])),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[3])),
            ],
            combs_r: [
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[0] + STEREO_SPREAD_48K)),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[1] + STEREO_SPREAD_48K)),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[2] + STEREO_SPREAD_48K)),
                CombFilter::new(comb_max(BASE_COMB_TUNINGS_48K[3] + STEREO_SPREAD_48K)),
            ],
            ap_l: [
                AllpassFilter::new(ap_max(BASE_AP_TUNINGS_48K[0])),
                AllpassFilter::new(ap_max(BASE_AP_TUNINGS_48K[1])),
            ],
            ap_r: [
                AllpassFilter::new(ap_max(BASE_AP_TUNINGS_48K[0] + STEREO_SPREAD_48K)),
                AllpassFilter::new(ap_max(BASE_AP_TUNINGS_48K[1] + STEREO_SPREAD_48K)),
            ],
        };
        s.retune();
        s
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.retune();
        }
    }

    fn retune(&mut self) {
        let sr_scale = (self.sample_rate as f32 / 48_000.0).clamp(0.5, 2.0);
        let size = self.room_type.size_scale();
        let spread = ((STEREO_SPREAD_48K as f32) * sr_scale) as usize;
        for i in 0..4 {
            let base = ((BASE_COMB_TUNINGS_48K[i] as f32) * sr_scale * size) as usize;
            self.combs_l[i].set_len(base);
            self.combs_r[i].set_len(base + spread);
        }
        for i in 0..2 {
            let base = ((BASE_AP_TUNINGS_48K[i] as f32) * sr_scale * size.min(1.1)) as usize;
            self.ap_l[i].set_len(base);
            self.ap_r[i].set_len(base + spread);
        }
    }

    pub fn clear(&mut self) {
        self.pre_delay_buf.fill(0.0);
        self.pre_delay_idx = 0;
        for c in &mut self.combs_l {
            c.clear();
        }
        for c in &mut self.combs_r {
            c.clear();
        }
        for a in &mut self.ap_l {
            a.clear();
        }
        for a in &mut self.ap_r {
            a.clear();
        }
    }

    /// Processa um frame e devolve somente o sinal **molhado (WET)** estéreo escalado por `mix`.
    #[inline]
    pub fn process_wet(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        room_type: ReverbType,
        decay: f32,
        damping: f32,
        pre_delay_ms: f32,
        mix: f32,
    ) -> (f32, f32) {
        if !enabled || mix <= 0.001 {
            return (0.0, 0.0);
        }
        if room_type != self.room_type {
            self.room_type = room_type;
            self.retune();
        }

        let mono_in = (left + right) * 0.5;
        let pd_samples = ((pre_delay_ms.clamp(0.0, 80.0) * 0.001) * self.sample_rate as f32) as usize;
        let pd_len = self.pre_delay_buf.len();
        let delayed_in = if pd_samples == 0 || pd_len == 0 {
            mono_in
        } else {
            let rd = (self.pre_delay_idx + pd_len - pd_samples.min(pd_len - 1)) % pd_len;
            let out = self.pre_delay_buf[rd];
            self.pre_delay_buf[self.pre_delay_idx] = mono_in;
            self.pre_delay_idx = (self.pre_delay_idx + 1) % pd_len;
            out
        };

        let fb = 0.55 + decay.clamp(0.05, 0.96) * 0.39;
        let damp = damping.clamp(0.05, 0.95);
        let scaled_in = delayed_in * 0.25;

        let mut wl = 0.0f32;
        let mut wr = 0.0f32;
        for i in 0..4 {
            wl += self.combs_l[i].process(scaled_in, fb, damp);
            wr += self.combs_r[i].process(scaled_in, fb, damp);
        }
        for i in 0..2 {
            wl = self.ap_l[i].process(wl);
            wr = self.ap_r[i].process(wr);
        }

        let m = mix.clamp(0.0, 1.0);
        (wl * 0.5 * m, wr * 0.5 * m)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelaySyncDiv {
    Off,
    Eighth,
    Quarter,
    DottedEighth,
    Half,
}

impl DelaySyncDiv {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Eighth => 1,
            Self::Quarter => 2,
            Self::DottedEighth => 3,
            Self::Half => 4,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Eighth,
            2 => Self::Quarter,
            3 => Self::DottedEighth,
            4 => Self::Half,
            _ => Self::Off,
        }
    }

    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Off => "Livre",
            Self::Eighth => "1/8",
            Self::Quarter => "1/4",
            Self::DottedEighth => "3/8·",
            Self::Half => "1/2",
        }
    }

    pub fn time_ms_for_bpm(self, bpm: f32, fallback_ms: f32) -> f32 {
        if self == Self::Off || !bpm.is_finite() || bpm < 40.0 || bpm > 240.0 {
            return fallback_ms.clamp(20.0, 1500.0);
        }
        let beat_ms = 60_000.0 / bpm;
        let mult = match self {
            Self::Off => 1.0,
            Self::Eighth => 0.5,
            Self::Quarter => 1.0,
            Self::DottedEighth => 0.75,
            Self::Half => 2.0,
        };
        (beat_ms * mult).clamp(25.0, 1500.0)
    }
}

/// Delay Estéreo / Ping-Pong com Sync BPM, filtro Hi-Cut na malha e função `ECHO HOLD`.
pub struct StereoDelay {
    sample_rate: u32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    idx: usize,
    lp_l: f32,
    lp_r: f32,
}

impl StereoDelay {
    pub fn new(sample_rate: u32) -> Self {
        let cap = (96_000.0_f32 * 1.65) as usize;
        Self {
            sample_rate: sample_rate.max(32_000),
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            idx: 0,
            lp_l: 0.0,
            lp_r: 0.0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(32_000);
    }

    pub fn clear(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.idx = 0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
    }

    /// Processa um frame e devolve somente o sinal **molhado (WET)** estéreo.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn process_wet(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        sync: DelaySyncDiv,
        bpm: f32,
        time_ms: f32,
        feedback: f32,
        ping_pong: bool,
        echo_hold: bool,
        mix: f32,
    ) -> (f32, f32) {
        let active = enabled || echo_hold;
        if !active {
            return (0.0, 0.0);
        }
        let len = self.buf_l.len();
        let eff_ms = sync.time_ms_for_bpm(bpm, time_ms);
        let delay_smp = ((eff_ms * 0.001) * self.sample_rate as f32)
            .round()
            .clamp(32.0, (len - 2) as f32) as usize;

        let rd = (self.idx + len - delay_smp) % len;
        let dl = self.buf_l[rd];
        let dr = self.buf_r[rd];

        // Filtro 1-pole suave (~4.5 kHz) estilo dub nas repetições para não embolar a voz
        let alpha = 0.35_f32;
        self.lp_l += alpha * (dl - self.lp_l);
        self.lp_r += alpha * (dr - self.lp_r);
        if self.lp_l.abs() < 1e-18 {
            self.lp_l = 0.0;
        }
        if self.lp_r.abs() < 1e-18 {
            self.lp_r = 0.0;
        }

        let fb = if echo_hold {
            0.94
        } else if enabled {
            feedback.clamp(0.0, 0.90)
        } else {
            0.0
        };

        let in_l = if active { left } else { 0.0 };
        let in_r = if active { right } else { 0.0 };
        let (next_l, next_r) = if ping_pong {
            let mono = (in_l + in_r) * 0.6;
            ((mono + self.lp_r * fb).tanh(), (self.lp_l * fb).tanh())
        } else {
            ((in_l + self.lp_l * fb).tanh(), (in_r + self.lp_r * fb).tanh())
        };

        self.buf_l[self.idx] = if next_l.is_finite() { next_l } else { 0.0 };
        self.buf_r[self.idx] = if next_r.is_finite() { next_r } else { 0.0 };
        self.idx = (self.idx + 1) % len;

        let eff_mix = if echo_hold {
            mix.max(0.58).clamp(0.0, 1.0)
        } else if enabled {
            mix.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (dl * eff_mix, dr * eff_mix)
    }
}

/// Filtro bipolar de DJ: `-1.0` = LPF fechado, `0.0` = bypass, `+1.0` = HPF fechado.
pub struct DjFilterFx {
    sample_rate: f64,
    last_pos: f32,
    l: BiquadEx,
    r: BiquadEx,
}

impl DjFilterFx {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(32_000) as f64,
            last_pos: 0.0,
            l: BiquadEx::identity(),
            r: BiquadEx::identity(),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(32_000) as f64;
        if (sr - self.sample_rate).abs() > 1.0 {
            self.sample_rate = sr;
            self.last_pos = 99.0; // força recálculo
        }
    }

    pub fn reset(&mut self) {
        self.l.reset_state();
        self.r.reset_state();
    }

    #[inline]
    pub fn process_frame(&mut self, left: f32, right: f32, pos: f32) -> (f32, f32) {
        let p = pos.clamp(-1.0, 1.0);
        if p.abs() < 0.02 {
            self.last_pos = 0.0;
            return (left, right);
        }
        if (p - self.last_pos).abs() > 0.005 {
            self.last_pos = p;
            if p < 0.0 {
                // Sweep exponencial LPF: 18 kHz -> 140 Hz
                let t = (p + 1.0) as f64; // 0 = 140 Hz, 1 = 18 kHz
                let freq = 140.0 * (18_000.0_f64 / 140.0).powf(t);
                self.l.update_low_pass(self.sample_rate, freq, 1.15);
                self.r.update_low_pass(self.sample_rate, freq, 1.15);
            } else {
                // Sweep exponencial HPF: 30 Hz -> 7.5 kHz
                let t = p as f64;
                let freq = 30.0 * (7_500.0_f64 / 30.0).powf(t);
                self.l.update_high_pass(self.sample_rate, freq, 1.15);
                self.r.update_high_pass(self.sample_rate, freq, 1.15);
            }
        }
        (self.l.process(left), self.r.process(right))
    }
}

/// Flanger estéreo leve com LFO senoidal.
pub struct FlangerFx {
    sample_rate: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    idx: usize,
    phase: f64,
}

impl FlangerFx {
    pub fn new(sample_rate: u32) -> Self {
        let cap = (96_000.0_f32 * 0.02) as usize;
        Self {
            sample_rate: sample_rate.max(32_000) as f32,
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            idx: 0,
            phase: 0.0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(32_000) as f32;
    }

    pub fn clear(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.idx = 0;
        self.phase = 0.0;
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        left: f32,
        right: f32,
        enabled: bool,
        rate_hz: f32,
        mix: f32,
    ) -> (f32, f32) {
        if !enabled || mix <= 0.001 {
            return (left, right);
        }
        let len = self.buf_l.len();
        let inc = TAU * rate_hz.clamp(0.1, 4.0) as f64 / self.sample_rate as f64;
        self.phase = (self.phase + inc) % TAU;
        let lfo_l = 0.5 + 0.5 * self.phase.sin() as f32;
        let lfo_r = 0.5 + 0.5 * (self.phase + 0.7).sin() as f32;

        let d_ms_l = 0.7 + lfo_l * 4.5;
        let d_ms_r = 0.7 + lfo_r * 4.5;
        let d_l = (d_ms_l * 0.001 * self.sample_rate).clamp(2.0, (len - 2) as f32);
        let d_r = (d_ms_r * 0.001 * self.sample_rate).clamp(2.0, (len - 2) as f32);

        let read_interp = |buf: &[f32], write_idx: usize, delay: f32| -> f32 {
            let i0 = delay.floor() as usize;
            let frac = delay - i0 as f32;
            let p0 = (write_idx + len - i0) % len;
            let p1 = (p0 + len - 1) % len;
            buf[p0] * (1.0 - frac) + buf[p1] * frac
        };

        let wl = read_interp(&self.buf_l, self.idx, d_l);
        let wr = read_interp(&self.buf_r, self.idx, d_r);

        let fb = 0.45_f32;
        self.buf_l[self.idx] = (left + wl * fb).clamp(-1.5, 1.5);
        self.buf_r[self.idx] = (right + wr * fb).clamp(-1.5, 1.5);
        self.idx = (self.idx + 1) % len;

        let m = mix.clamp(0.0, 1.0);
        let dry = 1.0 - m * 0.5;
        (left * dry + wl * m * 0.65, right * dry + wr * m * 0.65)
    }
}

/// Auto-Ducker (Talkover Inteligente) compartilhado entre Microfone (FLOW 8) e Sampler.
pub struct AutoDucker {
    sample_rate: f32,
    gain: f32,
    hold_samples: usize,
}

impl AutoDucker {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(32_000) as f32,
            gain: 1.0,
            hold_samples: 0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(32_000) as f32;
    }

    #[inline]
    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    #[inline]
    pub fn process_trigger(
        &mut self,
        trigger_active: bool,
        atten_db: f32,
        release_ms: f32,
    ) -> f32 {
        let min_gain = db_to_lin(-atten_db.clamp(2.0, 20.0));
        if trigger_active {
            self.hold_samples = (0.14 * self.sample_rate) as usize;
        } else if self.hold_samples > 0 {
            self.hold_samples -= 1;
        }
        let target = if self.hold_samples > 0 {
            min_gain
        } else {
            1.0
        };
        let coeff = if target < self.gain {
            // Attack rápido (~18 ms) para abrir espaço para a voz/vinheta imediatamente
            (-1.0 / (0.018 * self.sample_rate)).exp()
        } else {
            let rel_s = (release_ms.clamp(120.0, 1500.0) * 0.001).max(0.05);
            (-1.0 / (rel_s * self.sample_rate)).exp()
        };
        self.gain = coeff * self.gain + (1.0 - coeff) * target;
        self.gain.clamp(0.08, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_of_sine(freq_hz: f64, sr: u32, frames: usize, mut proc_fn: impl FnMut(f32) -> f32) -> f64 {
        let mut sum = 0.0f64;
        let skip = frames / 2;
        for i in 0..frames {
            let s = (TAU * freq_hz * i as f64 / sr as f64).sin() as f32 * 0.5;
            let y = proc_fn(s);
            if i >= skip {
                sum += (y as f64) * (y as f64);
            }
        }
        (sum / (frames - skip) as f64).sqrt()
    }

    #[test]
    fn test_telephone_fx_attenuates_sub_bass_and_ultra_highs() {
        let sr = 48_000u32;
        let mut fx_low = TelephoneFx::new(sr);
        let r_low = rms_of_sine(80.0, sr, 8192, |x| {
            fx_low
                .process_frame(x, x, true, TelephoneMode::Telefone, 0.3, 1.0)
                .0
        });
        let mut fx_mid = TelephoneFx::new(sr);
        let r_mid = rms_of_sine(1400.0, sr, 8192, |x| {
            fx_mid
                .process_frame(x, x, true, TelephoneMode::Telefone, 0.3, 1.0)
                .0
        });
        let mut fx_hi = TelephoneFx::new(sr);
        let r_hi = rms_of_sine(10_000.0, sr, 8192, |x| {
            fx_hi
                .process_frame(x, x, true, TelephoneMode::Telefone, 0.3, 1.0)
                .0
        });
        assert!(
            r_mid > r_low * 4.0,
            "mid={r_mid} should strongly exceed low={r_low}"
        );
        assert!(
            r_mid > r_hi * 4.0,
            "mid={r_mid} should strongly exceed hi={r_hi}"
        );
    }

    #[test]
    fn test_noise_gate_mutes_low_noise_and_opens_on_voice() {
        let sr = 48_000u32;
        let mut gate = NoiseGate::new(sr);
        let mut quiet_peak = 0.0f32;
        for _ in 0..16_000 {
            let (l, _) = gate.process_frame(0.001, 0.001, true, -35.0);
            quiet_peak = l.abs();
        }
        assert!(quiet_peak < 0.0002, "expected gate closed, got {quiet_peak}");

        let mut loud_peak = 0.0f32;
        for _ in 0..4_000 {
            let (l, _) = gate.process_frame(0.4, 0.4, true, -35.0);
            loud_peak = l.abs();
        }
        assert!(loud_peak > 0.35, "expected gate open, got {loud_peak}");
    }

    #[test]
    fn test_vocal_compressor_reduces_loud_peaks() {
        let sr = 48_000u32;
        let mut comp = VocalCompressor::new(sr);
        let mut out_l = 0.0f32;
        for _ in 0..8_000 {
            let (l, _) = comp.process_frame(0.9, 0.9, true, -18.0, 4.0, 0.0);
            out_l = l;
        }
        assert!(comp.last_gr_db > 6.0, "expected GR > 6 dB, got {}", comp.last_gr_db);
        assert!(out_l < 0.5, "expected compressed output < 0.5, got {out_l}");
    }

    #[test]
    fn test_stereo_reverb_and_panic_clear() {
        let sr = 48_000u32;
        let mut rev = StereoReverb::new(sr);
        let (mut wl, mut wr) = (0.0f32, 0.0f32);
        for i in 0..6_000 {
            let imp = if i < 200 { 0.7 } else { 0.0 };
            let (l, r) = rev.process_wet(imp, imp, true, ReverbType::Hall, 0.8, 0.35, 0.0, 0.8);
            wl = wl.max(l.abs());
            wr = wr.max(r.abs());
        }
        assert!(wl > 0.02 && wr > 0.02, "expected audible reverb tail ({wl}, {wr})");

        rev.clear();
        let (l2, r2) = rev.process_wet(0.0, 0.0, true, ReverbType::Hall, 0.8, 0.35, 0.0, 0.8);
        assert!(l2.abs() < 1e-6 && r2.abs() < 1e-6, "expected silent tail after panic clear");
    }

    #[test]
    fn test_stereo_delay_bpm_sync_and_echo_hold() {
        assert!((DelaySyncDiv::Quarter.time_ms_for_bpm(120.0, 300.0) - 500.0).abs() < 0.1);
        assert!((DelaySyncDiv::Eighth.time_ms_for_bpm(120.0, 300.0) - 250.0).abs() < 0.1);
        assert!((DelaySyncDiv::DottedEighth.time_ms_for_bpm(120.0, 300.0) - 375.0).abs() < 0.1);

        let sr = 48_000u32;
        let mut dly = StereoDelay::new(sr);
        let mut max_echo = 0.0f32;
        for i in 0..16_000 {
            let imp = if i < 64 { 0.8 } else { 0.0 };
            let (l, _) = dly.process_wet(imp, imp, true, DelaySyncDiv::Off, 120.0, 100.0, 0.5, false, true, 0.6);
            if i >= 4_500 {
                max_echo = max_echo.max(l.abs());
            }
        }
        assert!(max_echo > 0.15, "expected audible echo repeat, got {max_echo}");
        dly.clear();
        let (z, _) = dly.process_wet(0.0, 0.0, true, DelaySyncDiv::Off, 120.0, 100.0, 0.5, false, false, 0.6);
        assert!(z.abs() < 1e-6);
    }

    #[test]
    fn test_dj_filter_bipolar_bypass_and_cut() {
        let sr = 48_000u32;
        let mut f = DjFilterFx::new(sr);
        let (bl, br) = f.process_frame(0.42, -0.25, 0.0);
        assert!((bl - 0.42).abs() < 1e-6 && (br + 0.25).abs() < 1e-6);

        let r_lpf_hi = rms_of_sine(8_000.0, sr, 4096, |x| f.process_frame(x, x, -0.8).0);
        assert!(r_lpf_hi < 0.05, "LPF should strongly cut 8kHz, got {r_lpf_hi}");

        let mut f2 = DjFilterFx::new(sr);
        let r_hpf_lo = rms_of_sine(80.0, sr, 4096, |x| f2.process_frame(x, x, 0.8).0);
        assert!(r_hpf_lo < 0.05, "HPF should strongly cut 80Hz, got {r_hpf_lo}");
    }

    #[test]
    fn test_auto_ducker_attenuates_and_recovers() {
        let sr = 48_000u32;
        let mut duck = AutoDucker::new(sr);
        let mut g = 1.0f32;
        for _ in 0..8_000 {
            g = duck.process_trigger(true, 10.0, 200.0);
        }
        assert!(g < 0.45, "expected duck attenuation, got {g}");

        for _ in 0..60_000 {
            g = duck.process_trigger(false, 10.0, 200.0);
        }
        assert!(g > 0.95, "expected duck recovery near 1.0, got {g}");
    }

    #[test]
    fn test_feedback_suppressor_detects_and_attenuates_sine_feedback() {
        let sr = 48_000u32;
        let mut afb = FeedbackSuppressor::new(sr);
        let freq = 2_500.0_f32;
        let amp = 0.30_f32;
        let mut phase = 0.0_f32;
        let dphase = 2.0 * std::f32::consts::PI * freq / sr as f32;

        // Feed 2500 Hz sine with learn enabled (~0.5s = 24,000 samples)
        for _ in 0..24_000 {
            let s = amp * phase.sin();
            phase = (phase + dphase) % (2.0 * std::f32::consts::PI);
            let _ = afb.process_frame(s, s, true, true, 1);
        }

        let snap = afb.notches_snapshot();
        let detected = snap
            .iter()
            .flatten()
            .find(|n| (n.freq_hz - freq).abs() < 40.0);
        assert!(
            detected.is_some(),
            "expected feedback notch near {freq} Hz, got {:?}",
            snap
        );
        let notch = detected.unwrap();
        assert!(
            notch.depth_db <= -6.0,
            "expected notch attenuation <= -6 dB, got {}",
            notch.depth_db
        );

        let count_before_stop = snap.iter().flatten().count();

        // Turn learn OFF and verify corrective EQ attenuates 2500 Hz without adding notches
        let mut sum_sq_eq_on = 0.0_f64;
        let mut sum_sq_eq_off = 0.0_f64;
        let mut afb_bypass = FeedbackSuppressor::new(sr);
        afb_bypass.sync_notches(&[]);
        let n_eval = 4096usize;
        for _ in 0..n_eval {
            let s = amp * phase.sin();
            phase = (phase + dphase) % (2.0 * std::f32::consts::PI);
            let (out_on, _) = afb.process_frame(s, s, true, false, 1);
            let (out_off, _) = afb_bypass.process_frame(s, s, false, false, 1);
            sum_sq_eq_on += (out_on as f64) * (out_on as f64);
            sum_sq_eq_off += (out_off as f64) * (out_off as f64);
        }
        let rms_on = (sum_sq_eq_on / n_eval as f64).sqrt();
        let rms_off = (sum_sq_eq_off / n_eval as f64).sqrt();
        let atten_db = 20.0 * (rms_on / rms_off.max(1e-12)).log10();
        assert!(
            atten_db <= -4.0,
            "expected at least 4 dB attenuation with learn OFF, got {atten_db:.2} dB"
        );
        let count_after_stop = afb.notches_snapshot().iter().flatten().count();
        assert_eq!(
            count_before_stop, count_after_stop,
            "notch count must stay frozen when learn_enabled is false"
        );
    }

    #[test]
    fn test_feedback_suppressor_detects_low_frequency_140hz() {
        let sr = 48_000u32;
        let mut afb = FeedbackSuppressor::new(sr);
        let freq = 140.0_f32;
        let amp = 0.30_f32;
        let mut phase = 0.0_f32;
        let dphase = 2.0 * std::f32::consts::PI * freq / sr as f32;

        // 4 blocks of 4096 samples = 16,384; feed 24,000 (~0.5s)
        for _ in 0..24_000 {
            let s = amp * phase.sin();
            phase = (phase + dphase) % (2.0 * std::f32::consts::PI);
            let _ = afb.process_frame(s, s, true, true, 1);
        }

        let snap = afb.notches_snapshot();
        let detected = snap
            .iter()
            .flatten()
            .find(|n| (n.freq_hz - freq).abs() < 15.0);
        assert!(
            detected.is_some(),
            "expected low-frequency feedback notch near {freq} Hz, got {:?}",
            snap
        );
    }
}

pub const MAX_AFB_NOTCHES: usize = 6;
const AFB_FFT_N: usize = 4096;

/// Corte paramétrico individual do EQ Corretivo Anti-Microfonia.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedbackNotch {
    pub freq_hz: f32,
    pub depth_db: f32,
    pub q: f32,
}

/// Supressor de microfonia (Anti-Microfonia) `no-alloc` com banco de até 6 filtros Notch
/// separado do EQ principal do canal.
///
/// Quando `learn_enabled` está ligado, analisa blocos de áudio via FFT in-place e grava/aprofunda
/// cortes nas frequências de apito. Quando `learn_enabled` é desligado, o monitoramento para
/// (0% de CPU de FFT) e o EQ corretivo continua atuando normalmente.
pub struct FeedbackSuppressor {
    notches: [Option<FeedbackNotch>; MAX_AFB_NOTCHES],
    filters_l: [BiquadEx; MAX_AFB_NOTCHES],
    filters_r: [BiquadEx; MAX_AFB_NOTCHES],
    sample_rate: u32,
    dirty: bool,
    buf: Vec<f32>,
    buf_pos: usize,
    fft_re: Vec<f32>,
    fft_im: Vec<f32>,
    window: Vec<f32>,
    bitrev: Vec<usize>,
    tw_re: Vec<f32>,
    tw_im: Vec<f32>,
    candidate_bin: usize,
    candidate_streak: u8,
    cooldown_blocks: u8,
    was_learning: bool,
}

impl FeedbackSuppressor {
    pub fn new(sample_rate: u32) -> Self {
        Self::new_with_offset(sample_rate, 0)
    }

    pub fn new_with_offset(sample_rate: u32, buf_offset: usize) -> Self {
        let mut window = vec![0.0f32; AFB_FFT_N];
        let denom = (AFB_FFT_N - 1) as f64;
        for (i, w) in window.iter_mut().enumerate() {
            *w = (0.5 * (1.0 - (TAU * i as f64 / denom).cos())) as f32;
        }
        let mut bitrev = vec![0usize; AFB_FFT_N];
        let bits = AFB_FFT_N.trailing_zeros();
        for (i, slot) in bitrev.iter_mut().enumerate() {
            *slot = i.reverse_bits() >> (usize::BITS - bits);
        }
        let half = AFB_FFT_N / 2;
        let mut tw_re = vec![0.0f32; half];
        let mut tw_im = vec![0.0f32; half];
        for k in 0..half {
            let ang = -TAU * (k as f64) / (AFB_FFT_N as f64);
            tw_re[k] = ang.cos() as f32;
            tw_im[k] = ang.sin() as f32;
        }
        Self {
            notches: [None; MAX_AFB_NOTCHES],
            filters_l: [BiquadEx::identity(); MAX_AFB_NOTCHES],
            filters_r: [BiquadEx::identity(); MAX_AFB_NOTCHES],
            sample_rate: sample_rate.max(8_000),
            dirty: false,
            buf: vec![0.0; AFB_FFT_N],
            buf_pos: buf_offset % AFB_FFT_N,
            fft_re: vec![0.0; AFB_FFT_N],
            fft_im: vec![0.0; AFB_FFT_N],
            window,
            bitrev,
            tw_re,
            tw_im,
            candidate_bin: 0,
            candidate_streak: 0,
            cooldown_blocks: 0,
            was_learning: false,
        }
    }

    pub fn set_sample_rate(&mut self, sr: u32) {
        let sr = sr.max(8_000);
        if sr == self.sample_rate {
            return;
        }
        self.sample_rate = sr;
        for i in 0..MAX_AFB_NOTCHES {
            if let Some(n) = self.notches[i] {
                self.filters_l[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                self.filters_r[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
            }
        }
    }

    pub fn reset(&mut self) {
        for i in 0..MAX_AFB_NOTCHES {
            self.filters_l[i].reset_state();
            self.filters_r[i].reset_state();
        }
        self.buf.fill(0.0);
        self.buf_pos = 0;
        self.candidate_bin = 0;
        self.candidate_streak = 0;
        self.cooldown_blocks = 0;
        self.dirty = false;
        self.was_learning = false;
    }

    pub fn sync_notches(&mut self, list: &[FeedbackNotch]) {
        let sr = self.sample_rate as f64;
        for i in 0..MAX_AFB_NOTCHES {
            let next = list.get(i).map(|n| FeedbackNotch {
                freq_hz: n.freq_hz.clamp(80.0, 16_000.0),
                depth_db: n.depth_db.clamp(-24.0, -1.0),
                q: n.q.clamp(8.0, 40.0),
            });
            if self.notches[i] != next {
                let was_none = self.notches[i].is_none();
                self.notches[i] = next;
                if let Some(n) = next {
                    self.filters_l[i].update_peaking(sr, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                    self.filters_r[i].update_peaking(sr, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                    if was_none {
                        self.filters_l[i].reset_state();
                        self.filters_r[i].reset_state();
                    }
                } else {
                    self.filters_l[i] = BiquadEx::identity();
                    self.filters_r[i] = BiquadEx::identity();
                }
            }
        }
    }

    #[inline]
    pub fn notches_snapshot(&self) -> [Option<FeedbackNotch>; MAX_AFB_NOTCHES] {
        self.notches
    }

    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[inline]
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    #[inline]
    pub fn all_notches_saturated(&self) -> bool {
        self.notches
            .iter()
            .all(|slot| slot.is_some_and(|n| n.depth_db <= -17.9))
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        l: f32,
        r: f32,
        eq_enabled: bool,
        learn_enabled: bool,
        sensitivity: u8,
    ) -> (f32, f32) {
        let mut out_l = l;
        let mut out_r = r;

        if eq_enabled {
            for i in 0..MAX_AFB_NOTCHES {
                if self.notches[i].is_some() {
                    out_l = self.filters_l[i].process(out_l);
                    out_r = self.filters_r[i].process(out_r);
                }
            }
        }

        if !learn_enabled {
            if self.was_learning {
                self.buf_pos = 0;
                self.candidate_streak = 0;
                self.cooldown_blocks = 0;
                self.was_learning = false;
            }
            return (out_l, out_r);
        }

        self.was_learning = true;
        self.buf[self.buf_pos] = 0.5 * (out_l + out_r);
        self.buf_pos += 1;
        if self.buf_pos >= AFB_FFT_N {
            self.buf_pos = 0;
            self.analyze_block(sensitivity);
        }

        (out_l, out_r)
    }

    fn analyze_block(&mut self, sensitivity: u8) {
        if self.all_notches_saturated() {
            self.candidate_streak = 0;
            return;
        }
        if self.cooldown_blocks > 0 {
            self.cooldown_blocks -= 1;
            return;
        }

        let mut sum_sq = 0.0f64;
        for &s in &self.buf {
            let x = s as f64;
            sum_sq += x * x;
        }
        let rms = (sum_sq / AFB_FFT_N as f64).sqrt() as f32;
        let min_rms = match sensitivity {
            0 => 0.015,
            1 => 0.010,
            _ => 0.007,
        };
        if rms < min_rms {
            self.candidate_streak = 0;
            return;
        }

        for i in 0..AFB_FFT_N {
            self.fft_re[i] = self.buf[i] * self.window[i];
            self.fft_im[i] = 0.0;
        }
        fft_radix2_cached(&mut self.fft_re, &mut self.fft_im, &self.bitrev, &self.tw_re, &self.tw_im);

        let sr = self.sample_rate as f32;
        let bin_min = ((80.0 * AFB_FFT_N as f32 / sr).round() as usize).clamp(6, AFB_FFT_N / 2 - 20);
        let bin_max = ((12_000.0 * AFB_FFT_N as f32 / sr).round() as usize).clamp(bin_min + 1, AFB_FFT_N / 2 - 14);

        let mut peak_bin = bin_min;
        let mut peak_power = 0.0f32;
        for k in bin_min..=bin_max {
            let re = self.fft_re[k];
            let im = self.fft_im[k];
            let p = re * re + im * im;
            if p > peak_power {
                peak_power = p;
                peak_bin = k;
            }
        }
        if peak_power <= 1e-12 {
            self.candidate_streak = 0;
            return;
        }

        let bg_lo = peak_bin.saturating_sub(12).max(2);
        let bg_l_end = peak_bin.saturating_sub(3);
        let bg_r_start = (peak_bin + 4).min(AFB_FFT_N / 2 - 1);
        let bg_r_end = (peak_bin + 12).min(AFB_FFT_N / 2 - 1);
        let mut bg_sum = 0.0f32;
        let mut bg_cnt = 0usize;
        for k in bg_lo..bg_l_end {
            bg_sum += self.fft_re[k] * self.fft_re[k] + self.fft_im[k] * self.fft_im[k];
            bg_cnt += 1;
        }
        for k in bg_r_start..=bg_r_end {
            bg_sum += self.fft_re[k] * self.fft_re[k] + self.fft_im[k] * self.fft_im[k];
            bg_cnt += 1;
        }
        let local_avg = (bg_sum / bg_cnt.max(1) as f32).max(1e-18);

        let near_sum = (self.fft_re[peak_bin - 2] * self.fft_re[peak_bin - 2]
            + self.fft_im[peak_bin - 2] * self.fft_im[peak_bin - 2])
            + (self.fft_re[peak_bin - 3] * self.fft_re[peak_bin - 3]
                + self.fft_im[peak_bin - 3] * self.fft_im[peak_bin - 3])
            + (self.fft_re[peak_bin + 2] * self.fft_re[peak_bin + 2]
                + self.fft_im[peak_bin + 2] * self.fft_im[peak_bin + 2])
            + (self.fft_re[peak_bin + 3] * self.fft_re[peak_bin + 3]
                + self.fft_im[peak_bin + 3] * self.fft_im[peak_bin + 3]);
        let near_avg = (near_sum * 0.25).max(1e-18);
        if peak_power <= 4.0 * near_avg {
            self.candidate_streak = 0;
            return;
        }

        let prominence_db = 10.0 * (peak_power / local_avg).log10();
        let (min_prom_db, req_streak) = match sensitivity {
            0 => (20.0f32, 5u8),
            1 => (16.0f32, 4u8),
            _ => (13.0f32, 3u8),
        };
        if prominence_db < min_prom_db {
            self.candidate_streak = 0;
            return;
        }

        if self.candidate_streak > 0 && peak_bin.abs_diff(self.candidate_bin) <= 1 {
            self.candidate_streak = self.candidate_streak.saturating_add(1);
        } else {
            self.candidate_bin = peak_bin;
            self.candidate_streak = 1;
        }
        if self.candidate_streak < req_streak {
            return;
        }

        let m_l = (self.fft_re[peak_bin - 1].hypot(self.fft_im[peak_bin - 1])).max(1e-9).ln();
        let m_c = (self.fft_re[peak_bin].hypot(self.fft_im[peak_bin])).max(1e-9).ln();
        let m_r = (self.fft_re[peak_bin + 1].hypot(self.fft_im[peak_bin + 1])).max(1e-9).ln();
        let denom = m_l - 2.0 * m_c + m_r;
        let delta = if denom.abs() > 1e-6 {
            (0.5 * (m_l - m_r) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let freq_hz = ((peak_bin as f32 + delta) * sr / AFB_FFT_N as f32).clamp(80.0, 16_000.0);

        let mut updated = false;
        for i in 0..MAX_AFB_NOTCHES {
            if let Some(mut n) = self.notches[i]
                && (n.freq_hz - freq_hz).abs() <= n.freq_hz * 0.035
            {
                n.depth_db = (n.depth_db - 3.0).max(-18.0);
                self.notches[i] = Some(n);
                self.filters_l[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                self.filters_r[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                updated = true;
                break;
            }
        }
        if !updated {
            for i in 0..MAX_AFB_NOTCHES {
                if self.notches[i].is_none() {
                    let n = FeedbackNotch {
                        freq_hz,
                        depth_db: -6.0,
                        q: 24.0,
                    };
                    self.notches[i] = Some(n);
                    self.filters_l[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                    self.filters_r[i].update_peaking(sr as f64, n.freq_hz as f64, n.q as f64, n.depth_db as f64);
                    self.filters_l[i].reset_state();
                    self.filters_r[i].reset_state();
                    updated = true;
                    break;
                }
            }
        }

        if updated {
            self.dirty = true;
            self.candidate_streak = 0;
            self.cooldown_blocks = 3;
        }
    }
}

fn fft_radix2_cached(
    re: &mut [f32],
    im: &mut [f32],
    bitrev: &[usize],
    tw_re: &[f32],
    tw_im: &[f32],
) {
    let n = AFB_FFT_N;
    for (i, &j) in bitrev.iter().enumerate() {
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = n / len;
        let mut i = 0usize;
        while i < n {
            let mut tw_idx = 0usize;
            for k in 0..half {
                let w_re = tw_re[tw_idx];
                let w_im = tw_im[tw_idx];
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                tw_idx += step;
            }
            i += len;
        }
        len <<= 1;
    }
}
