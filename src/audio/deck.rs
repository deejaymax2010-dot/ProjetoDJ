use crate::audio::decode::TrackAudio;
use crate::audio::formant::StereoFormantShifter;
use crossbeam_channel::{Receiver, Sender, unbounded};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use timestretch::{
    Backend, Parameters, PitchRatio, PreparedSession, ProcessStatus, RatePolicy, SessionConfig,
    SessionError, SourceAccess, StreamSession, TempoRate, Transport,
};

const RING_CAPACITY: usize = 16_384;
const TARGET_PLAYING_FILL: usize = 2_048;
const TARGET_PAUSED_PREFILL: usize = 1_536;
const OUTPUT_READ_BLOCK: usize = 256;

#[derive(Clone, Copy, Debug)]
pub struct AudioFrame {
    pub epoch: u64,
    pub source_frame: u64,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeckId {
    A,
    B,
}

impl DeckId {
    pub fn label(self) -> &'static str {
        match self {
            Self::A => "DECK A",
            Self::B => "DECK B",
        }
    }
}

pub struct DeckShared {
    pub playing: AtomicBool,
    pub epoch: AtomicU64,
    pub position_frames: AtomicU64,
    pub total_frames: AtomicU64,
    pub source_sample_rate: AtomicU32,
    pub tempo_ratio_bits: AtomicU32,
    pub key_lock: AtomicBool,
    pub pitch_semitones_bits: AtomicU32,
    pub formant_semitones_bits: AtomicU32,
    pub formant_auto: AtomicBool,
    pub cue_frame: AtomicU64,
    pub volume_bits: AtomicU32,
    pub lufs_gain_bits: AtomicU32,
    pub eq_low_bits: AtomicU32,
    pub eq_mid_bits: AtomicU32,
    pub eq_high_bits: AtomicU32,
    pub pfl_cue: AtomicBool,
    pub peak_l_bits: AtomicU32,
    pub peak_r_bits: AtomicU32,
    pub track_finished: AtomicBool,
    pub has_track: AtomicBool,
}

impl DeckShared {
    pub fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            epoch: AtomicU64::new(1),
            position_frames: AtomicU64::new(0),
            total_frames: AtomicU64::new(0),
            source_sample_rate: AtomicU32::new(44_100),
            tempo_ratio_bits: AtomicU32::new(1.0_f32.to_bits()),
            key_lock: AtomicBool::new(true),
            pitch_semitones_bits: AtomicU32::new(0.0_f32.to_bits()),
            formant_semitones_bits: AtomicU32::new(0.0_f32.to_bits()),
            formant_auto: AtomicBool::new(true),
            cue_frame: AtomicU64::new(0),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            lufs_gain_bits: AtomicU32::new(1.0_f32.to_bits()),
            eq_low_bits: AtomicU32::new(0.0_f32.to_bits()),
            eq_mid_bits: AtomicU32::new(0.0_f32.to_bits()),
            eq_high_bits: AtomicU32::new(0.0_f32.to_bits()),
            pfl_cue: AtomicBool::new(false),
            peak_l_bits: AtomicU32::new(0.0_f32.to_bits()),
            peak_r_bits: AtomicU32::new(0.0_f32.to_bits()),
            track_finished: AtomicBool::new(false),
            has_track: AtomicBool::new(false),
        }
    }

    #[inline]
    pub fn tempo_ratio(&self) -> f32 {
        f32::from_bits(self.tempo_ratio_bits.load(Ordering::Relaxed)).clamp(0.5, 2.0)
    }

    #[inline]
    pub fn set_tempo_ratio(&self, ratio: f32) {
        self.tempo_ratio_bits
            .store(ratio.clamp(0.5, 2.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn pitch_semitones(&self) -> f32 {
        f32::from_bits(self.pitch_semitones_bits.load(Ordering::Relaxed)).clamp(-12.0, 12.0)
    }

    #[inline]
    pub fn set_pitch_semitones(&self, st: f32) {
        self.pitch_semitones_bits
            .store(st.clamp(-12.0, 12.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn formant_semitones(&self) -> f32 {
        f32::from_bits(self.formant_semitones_bits.load(Ordering::Relaxed)).clamp(-12.0, 12.0)
    }

    #[inline]
    pub fn set_formant_semitones(&self, st: f32) {
        self.formant_semitones_bits
            .store(st.clamp(-12.0, 12.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    #[inline]
    pub fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn lufs_gain(&self) -> f32 {
        f32::from_bits(self.lufs_gain_bits.load(Ordering::Relaxed)).clamp(0.2, 3.0)
    }

    #[inline]
    pub fn set_lufs_gain(&self, gain: f32) {
        let g = if gain.is_finite() {
            gain.clamp(0.2, 3.0)
        } else {
            1.0
        };
        self.lufs_gain_bits.store(g.to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn eq_gains(&self) -> (f32, f32, f32) {
        (
            f32::from_bits(self.eq_low_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.eq_mid_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.eq_high_bits.load(Ordering::Relaxed)),
        )
    }

    #[inline]
    pub fn set_eq_gains(&self, low: f32, mid: f32, high: f32) {
        self.eq_low_bits
            .store(low.clamp(-24.0, 12.0).to_bits(), Ordering::Relaxed);
        self.eq_mid_bits
            .store(mid.clamp(-24.0, 12.0).to_bits(), Ordering::Relaxed);
        self.eq_high_bits
            .store(high.clamp(-24.0, 12.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak_l_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.peak_r_bits.load(Ordering::Relaxed)),
        )
    }

    pub fn position_secs(&self) -> f64 {
        let sr = self.source_sample_rate.load(Ordering::Relaxed).max(1) as f64;
        self.position_frames.load(Ordering::Relaxed) as f64 / sr
    }

    pub fn duration_secs(&self) -> f64 {
        let sr = self.source_sample_rate.load(Ordering::Relaxed).max(1) as f64;
        self.total_frames.load(Ordering::Relaxed) as f64 / sr
    }

    pub fn remaining_secs(&self) -> f64 {
        let ratio = self.tempo_ratio().max(0.25) as f64;
        (self.duration_secs() - self.position_secs()).max(0.0) / ratio
    }
}

pub enum DeckCommand {
    LoadTrack(Arc<TrackAudio>, u32),
    #[allow(dead_code)]
    Unload,
    Play,
    Pause,
    Seek(u64),
    SetTempo { ratio: f32, key_lock: bool },
    SetPitchFormant { pitch_semitones: f32, formant_semitones: f32 },
    SetOutputSampleRate(u32),
}

pub struct DeckHandle {
    pub id: DeckId,
    pub shared: Arc<DeckShared>,
    cmd_tx: Sender<DeckCommand>,
}

impl DeckHandle {
    pub fn spawn(id: DeckId, initial_output_sr: u32) -> (Self, Consumer<AudioFrame>) {
        let shared = Arc::new(DeckShared::new());
        let (prod, cons) = RingBuffer::<AudioFrame>::new(RING_CAPACITY);
        let (cmd_tx, cmd_rx) = unbounded::<DeckCommand>();

        let worker_shared = Arc::clone(&shared);
        let name = match id {
            DeckId::A => "rustdj-deck-a",
            DeckId::B => "rustdj-deck-b",
        };
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let mut worker = DeckWorker::new(worker_shared, prod, cmd_rx, initial_output_sr);
                worker.run();
            })
            .expect("Falha ao criar thread de deck");

        (Self { id, shared, cmd_tx }, cons)
    }

    pub fn load_track(&self, audio: Arc<TrackAudio>, output_sr: u32) {
        self.shared.playing.store(false, Ordering::Release);
        self.shared.track_finished.store(false, Ordering::Release);
        self.shared.has_track.store(true, Ordering::Release);
        self.shared
            .total_frames
            .store(audio.total_frames, Ordering::Release);
        self.shared
            .source_sample_rate
            .store(audio.sample_rate, Ordering::Release);
        self.shared.position_frames.store(0, Ordering::Release);
        self.shared.cue_frame.store(0, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::LoadTrack(audio, output_sr));
    }

    #[allow(dead_code)]
    pub fn unload(&self) {
        self.shared.playing.store(false, Ordering::Release);
        self.shared.has_track.store(false, Ordering::Release);
        self.shared.track_finished.store(false, Ordering::Release);
        self.shared.position_frames.store(0, Ordering::Release);
        self.shared.total_frames.store(0, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::Unload);
    }

    pub fn play(&self) {
        if !self.shared.has_track.load(Ordering::Acquire) {
            return;
        }
        if self.shared.track_finished.load(Ordering::Acquire) {
            self.seek(0);
        }
        self.shared.playing.store(true, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::Play);
    }

    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::Pause);
    }

    pub fn toggle_play(&self) {
        if self.shared.playing.load(Ordering::Acquire) {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn seek(&self, target_frame: u64) {
        let total = self.shared.total_frames.load(Ordering::Acquire);
        let clamped = target_frame.min(total.saturating_sub(1));
        self.shared.track_finished.store(false, Ordering::Release);
        self.shared.position_frames.store(clamped, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::Seek(clamped));
    }

    pub fn set_cue_here(&self) {
        let pos = self.shared.position_frames.load(Ordering::Acquire);
        self.shared.cue_frame.store(pos, Ordering::Release);
    }

    pub fn jump_to_cue_and_pause(&self) {
        self.pause();
        let cue = self.shared.cue_frame.load(Ordering::Acquire);
        self.seek(cue);
    }

    pub fn set_tempo(&self, ratio: f32, key_lock: bool) {
        let clamped = ratio.clamp(0.5, 2.0);
        self.shared.set_tempo_ratio(clamped);
        self.shared.key_lock.store(key_lock, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::SetTempo {
            ratio: clamped,
            key_lock,
        });
    }

    pub fn set_pitch_formant(&self, pitch_st: f32, formant_st: f32, formant_auto: bool) {
        let p = pitch_st.clamp(-12.0, 12.0);
        let f = formant_st.clamp(-12.0, 12.0);
        self.shared.set_pitch_semitones(p);
        self.shared.set_formant_semitones(f);
        self.shared.formant_auto.store(formant_auto, Ordering::Release);
        let _ = self.cmd_tx.send(DeckCommand::SetPitchFormant {
            pitch_semitones: p,
            formant_semitones: f,
        });
    }

    pub fn set_output_sample_rate(&self, sr: u32) {
        let _ = self.cmd_tx.send(DeckCommand::SetOutputSampleRate(sr));
    }
}

fn build_parameters(ratio: f32, key_lock: bool, pitch_semitones: f32) -> Parameters {
    let clamped = (ratio as f64).clamp(0.5, 2.0);
    let tempo = TempoRate::new(clamped).unwrap_or(TempoRate::UNITY);
    let key_factor = 2.0_f64.powf((pitch_semitones as f64).clamp(-12.0, 12.0) / 12.0);
    let target_pitch = if key_lock {
        key_factor
    } else {
        (clamped * key_factor).clamp(0.25, 4.0)
    };
    Parameters {
        tempo,
        pitch: PitchRatio::new(target_pitch).unwrap_or(PitchRatio::UNITY),
        ..Parameters::default()
    }
}

fn create_session(
    audio: &TrackAudio,
    output_sr: u32,
    params: Parameters,
) -> Result<StreamSession, SessionError> {
    let prepared = PreparedSession::new(SessionConfig {
        source_sample_rate: audio.sample_rate.clamp(32_000, 192_000),
        output_sample_rate: output_sr.clamp(32_000, 192_000),
        channels: 2,
        backend: Backend::Portable,
        rate_policy: RatePolicy::AllowConversion,
        source_access: SourceAccess::Seekable,
        source_frames: Some(audio.total_frames),
        parameters: params,
        max_inflight_frames: 65_536,
        max_commands: 64,
    })?;
    let mut session = prepared.activate();
    session.set_transport(Transport::Playing);
    Ok(session)
}

struct DeckWorker {
    shared: Arc<DeckShared>,
    prod: Producer<AudioFrame>,
    cmd_rx: Receiver<DeckCommand>,
    audio: Option<Arc<TrackAudio>>,
    session: Option<StreamSession>,
    output_sr: u32,
    epoch: u64,
    desired_ratio: f32,
    desired_key_lock: bool,
    desired_pitch_st: f32,
    desired_formant_st: f32,
    applied_ratio: f32,
    applied_key_lock: bool,
    applied_pitch_st: f32,
    formant_shifter: StereoFormantShifter,
    next_cmd_id: u64,
    last_schedule_at: Instant,
    supply_buf: Vec<f32>,
    output_buf: Vec<f32>,
    last_pos_f64: f64,
    prefilled_for_epoch: usize,
}

impl DeckWorker {
    fn new(
        shared: Arc<DeckShared>,
        prod: Producer<AudioFrame>,
        cmd_rx: Receiver<DeckCommand>,
        output_sr: u32,
    ) -> Self {
        let epoch = shared.epoch.load(Ordering::Acquire);
        Self {
            shared,
            prod,
            cmd_rx,
            audio: None,
            session: None,
            output_sr: output_sr.clamp(32_000, 192_000),
            epoch,
            desired_ratio: 1.0,
            desired_key_lock: true,
            desired_pitch_st: 0.0,
            desired_formant_st: 0.0,
            applied_ratio: 1.0,
            applied_key_lock: true,
            applied_pitch_st: 0.0,
            formant_shifter: StereoFormantShifter::new(),
            next_cmd_id: 1,
            last_schedule_at: Instant::now(),
            supply_buf: vec![0.0; 2048 * 2],
            output_buf: vec![0.0; OUTPUT_READ_BLOCK * 2],
            last_pos_f64: 0.0,
            prefilled_for_epoch: 0,
        }
    }

    fn bump_epoch(&mut self) {
        self.epoch += 1;
        self.prefilled_for_epoch = 0;
        self.shared.epoch.store(self.epoch, Ordering::Release);
    }

    fn invalidate_paused_prefill(&mut self) {
        if self.shared.playing.load(Ordering::Acquire)
            || self.prefilled_for_epoch == 0
            || self.session.is_none()
        {
            return;
        }
        let pos = self.shared.position_frames.load(Ordering::Acquire);
        self.bump_epoch();
        self.formant_shifter.reset();
        if let Some(session) = &mut self.session {
            if let Err(err) = session.seek(pos) {
                log::warn!("Erro ao re-sincronizar prefill pausado em {pos}: {err}");
            } else {
                self.last_pos_f64 = pos as f64;
            }
        }
        self.last_schedule_at = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
    }

    fn handle_command(&mut self, cmd: DeckCommand) {
        match cmd {
            DeckCommand::LoadTrack(audio, out_sr) => {
                self.output_sr = out_sr.clamp(32_000, 192_000);
                self.bump_epoch();
                self.formant_shifter.reset();
                self.desired_ratio = self.shared.tempo_ratio();
                self.desired_key_lock = self.shared.key_lock.load(Ordering::Acquire);
                self.desired_pitch_st = self.shared.pitch_semitones();
                self.desired_formant_st = self.shared.formant_semitones();
                let params = build_parameters(
                    self.desired_ratio,
                    self.desired_key_lock,
                    self.desired_pitch_st,
                );
                match create_session(&audio, self.output_sr, params) {
                    Ok(session) => {
                        self.session = Some(session);
                        self.audio = Some(audio);
                        self.applied_ratio = self.desired_ratio;
                        self.applied_key_lock = self.desired_key_lock;
                        self.applied_pitch_st = self.desired_pitch_st;
                        self.last_pos_f64 = 0.0;
                    }
                    Err(err) => {
                        log::error!("Falha ao inicializar StreamSession: {err}");
                        self.session = None;
                        self.audio = None;
                    }
                }
            }
            DeckCommand::Unload => {
                self.bump_epoch();
                self.formant_shifter.reset();
                self.session = None;
                self.audio = None;
                self.last_pos_f64 = 0.0;
            }
            DeckCommand::Play | DeckCommand::Pause => {}
            DeckCommand::Seek(target) => {
                if self.session.is_some() {
                    self.bump_epoch();
                    self.formant_shifter.reset();
                    if let Some(session) = &mut self.session {
                        if let Err(err) = session.seek(target) {
                            log::warn!("Seek erro para frame {target}: {err}");
                        } else {
                            self.last_pos_f64 = target as f64;
                        }
                    }
                }
            }
            DeckCommand::SetTempo { ratio, key_lock } => {
                let new_ratio = ratio.clamp(0.5, 2.0);
                let changed = (new_ratio - self.desired_ratio).abs() > 0.0001
                    || key_lock != self.desired_key_lock;
                self.desired_ratio = new_ratio;
                self.desired_key_lock = key_lock;
                if changed {
                    self.invalidate_paused_prefill();
                }
            }
            DeckCommand::SetPitchFormant {
                pitch_semitones,
                formant_semitones,
            } => {
                let new_pitch = pitch_semitones.clamp(-12.0, 12.0);
                let new_formant = formant_semitones.clamp(-12.0, 12.0);
                let changed = (new_pitch - self.desired_pitch_st).abs() > 0.005
                    || (new_formant - self.desired_formant_st).abs() > 0.005;
                self.desired_pitch_st = new_pitch;
                self.desired_formant_st = new_formant;
                if changed {
                    self.invalidate_paused_prefill();
                }
            }
            DeckCommand::SetOutputSampleRate(new_sr) => {
                let clamped = new_sr.clamp(32_000, 192_000);
                if clamped == self.output_sr {
                    return;
                }
                self.output_sr = clamped;
                if let Some(audio) = self.audio.clone() {
                    let resume_frame = self.shared.position_frames.load(Ordering::Acquire);
                    self.bump_epoch();
                    self.formant_shifter.reset();
                    let params = build_parameters(
                        self.desired_ratio,
                        self.desired_key_lock,
                        self.desired_pitch_st,
                    );
                    if let Ok(mut session) = create_session(&audio, self.output_sr, params) {
                        if resume_frame > 0 {
                            let _ = session.seek(resume_frame);
                        }
                        self.session = Some(session);
                        self.applied_ratio = self.desired_ratio;
                        self.applied_key_lock = self.desired_key_lock;
                        self.applied_pitch_st = self.desired_pitch_st;
                        self.last_pos_f64 = resume_frame as f64;
                    }
                }
            }
        }
    }

    fn drain_commands_nonblocking(&mut self) -> bool {
        let mut got_any = false;
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            got_any = true;
            self.handle_command(cmd);
        }
        got_any
    }

    fn maybe_apply_tempo_change(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        let ratio_diff = (self.desired_ratio - self.applied_ratio).abs();
        let kl_diff = self.desired_key_lock != self.applied_key_lock;
        let pitch_diff = (self.desired_pitch_st - self.applied_pitch_st).abs();
        if ratio_diff < 0.0005 && !kl_diff && pitch_diff < 0.01 {
            return;
        }
        if self.last_schedule_at.elapsed() < Duration::from_millis(12) {
            return;
        }
        let params = build_parameters(
            self.desired_ratio,
            self.desired_key_lock,
            self.desired_pitch_st,
        );
        let cmd_id = self.next_cmd_id;
        self.next_cmd_id += 1;
        let horizon = session.commit_horizon();
        match session.schedule(cmd_id, horizon, params) {
            Ok(()) => {
                self.applied_ratio = self.desired_ratio;
                self.applied_key_lock = self.desired_key_lock;
                self.applied_pitch_st = self.desired_pitch_st;
                self.last_schedule_at = Instant::now();
            }
            Err(SessionError::Capacity) => {
                // Drain events and retry on next cycle
                while session.next_applied().is_some() {}
            }
            Err(err) => {
                log::warn!("Erro ao agendar pitch/tempo: {err}");
            }
        }
    }

    fn render_step(&mut self) -> bool {
        self.maybe_apply_tempo_change();

        let mut faulted = false;
        let produced = 'step: {
            let (Some(audio), Some(session)) = (&self.audio, &mut self.session) else {
                break 'step false;
            };

            while session.next_applied().is_some() {}

            if session.finished() {
                self.shared.track_finished.store(true, Ordering::Release);
                self.shared.playing.store(false, Ordering::Release);
                break 'step false;
            }

            if self.prod.slots() < OUTPUT_READ_BLOCK {
                break 'step false;
            }

            let report = session.advance(4);
            while session.next_applied().is_some() {}

            match report.status {
                ProcessStatus::NeedSource => {
                    if let Some(req) = session.source_request() {
                        let start = req.start_frame as usize;
                        let total = audio.total_frames as usize;
                        let avail = total.saturating_sub(start);
                        let frames = req.frames.min(avail);
                        if frames > 0 {
                            let sample_start = start * 2;
                            let sample_count = frames * 2;
                            if self.supply_buf.len() < sample_count {
                                self.supply_buf.resize(sample_count, 0.0);
                            }
                            let inv = 1.0 / 32768.0;
                            for (dst, &src) in self.supply_buf[..sample_count]
                                .iter_mut()
                                .zip(&audio.pcm_i16[sample_start..sample_start + sample_count])
                            {
                                *dst = src as f32 * inv;
                            }
                            if let Err(err) = session.supply(req, &self.supply_buf[..sample_count])
                            {
                                log::warn!("Erro em session.supply: {err}");
                            }
                        } else {
                            let _ = session.finish_input();
                        }
                    }
                }
                ProcessStatus::Fault => {
                    if let Some(fault) = session.fault() {
                        log::error!("Falha DSP timestretch: {fault}");
                    }
                    self.shared.playing.store(false, Ordering::Release);
                    faulted = true;
                    break 'step false;
                }
                ProcessStatus::Finished => {
                    self.shared.track_finished.store(true, Ordering::Release);
                    self.shared.playing.store(false, Ordering::Release);
                    break 'step false;
                }
                _ => {}
            }

            let max_read = self.prod.slots().min(OUTPUT_READ_BLOCK);
            if max_read == 0 {
                break 'step false;
            }
            let stamp = match session.read_output(&mut self.output_buf[..max_read * 2]) {
                Ok(s) => s,
                Err(err) => {
                    log::warn!("Erro em read_output: {err}");
                    break 'step false;
                }
            };

            if stamp.frames > 0 {
                let prev_pos = self.last_pos_f64;
                if let Ok(receipt) = stamp.consumed(stamp.frames)
                    && let Err(err) = session.acknowledge(receipt)
                {
                    log::warn!("Erro em acknowledge: {err}");
                }
                let new_pos = session.position();
                self.last_pos_f64 = new_pos;

                // Real-time cepstral Formant Shift (zero-cost bypass when formant_semitones == 0)
                self.formant_shifter.process_interleaved(
                    &mut self.output_buf[..stamp.frames * 2],
                    self.desired_formant_st,
                    self.output_sr,
                );

                let n = stamp.frames as f64;
                for i in 0..stamp.frames {
                    let frac = (i + 1) as f64 / n;
                    let frame_pos =
                        (prev_pos + (new_pos - prev_pos) * frac).max(0.0).round() as u64;
                    let _ = self.prod.push(AudioFrame {
                        epoch: self.epoch,
                        source_frame: frame_pos,
                        left: self.output_buf[i * 2],
                        right: self.output_buf[i * 2 + 1],
                    });
                }
                self.prefilled_for_epoch += stamp.frames;
                if session.finished() {
                    self.shared.track_finished.store(true, Ordering::Release);
                    self.shared.playing.store(false, Ordering::Release);
                }
                break 'step true;
            }

            false
        };

        if faulted {
            self.session = None;
            return false;
        }
        produced
    }

    fn run(&mut self) {
        let mut paused_stall_steps: u32 = 0;
        loop {
            if self.drain_commands_nonblocking() {
                paused_stall_steps = 0;
            }

            let is_playing = self.shared.playing.load(Ordering::Acquire);
            if is_playing {
                paused_stall_steps = 0;
            }
            let has_session = self.session.is_some();

            if !has_session {
                let Ok(cmd) = self.cmd_rx.recv() else {
                    break;
                };
                paused_stall_steps = 0;
                self.handle_command(cmd);
                continue;
            }

            let queued_slots = RING_CAPACITY.saturating_sub(self.prod.slots());
            let need_more = if is_playing {
                queued_slots < TARGET_PLAYING_FILL
            } else {
                self.prefilled_for_epoch < TARGET_PAUSED_PREFILL
                    && self.prod.slots() >= OUTPUT_READ_BLOCK
            };

            if !need_more {
                if is_playing {
                    std::thread::sleep(Duration::from_millis(2));
                } else {
                    let Ok(cmd) = self.cmd_rx.recv() else {
                        break;
                    };
                    paused_stall_steps = 0;
                    self.handle_command(cmd);
                }
                continue;
            }

            let produced = self.render_step();
            if produced {
                paused_stall_steps = 0;
            } else if is_playing {
                std::thread::sleep(Duration::from_millis(1));
            } else if self.session.is_none() || self.session.as_ref().is_some_and(|s| s.finished())
            {
                let Ok(cmd) = self.cmd_rx.recv() else {
                    break;
                };
                paused_stall_steps = 0;
                self.handle_command(cmd);
            } else {
                paused_stall_steps = paused_stall_steps.saturating_add(1);
                if paused_stall_steps > 64 {
                    let Ok(cmd) = self.cmd_rx.recv() else {
                        break;
                    };
                    paused_stall_steps = 0;
                    self.handle_command(cmd);
                } else if paused_stall_steps > 8 {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
}

#[cfg(test)]
pub fn render_for_test(audio: &TrackAudio, ratio: f32, key_lock: bool) -> Result<Vec<f32>, SessionError> {
    let params = build_parameters(ratio, key_lock, 0.0);
    let mut session = create_session(audio, audio.sample_rate, params)?;
    let mut supply_buf = vec![0.0f32; 2048 * 2];
    let mut out_block = vec![0.0f32; 512 * 2];
    let mut rendered = Vec::new();
    let inv = 1.0 / 32768.0;

    while !session.finished() {
        let rep = session.advance(4);
        while session.next_applied().is_some() {}
        match rep.status {
            ProcessStatus::NeedSource => {
                if let Some(req) = session.source_request() {
                    let start = req.start_frame as usize;
                    let frames = req.frames.min((audio.total_frames as usize).saturating_sub(start));
                    if frames > 0 {
                        let count = frames * 2;
                        for (dst, &src) in supply_buf[..count]
                            .iter_mut()
                            .zip(&audio.pcm_i16[start * 2..start * 2 + count])
                        {
                            *dst = src as f32 * inv;
                        }
                        session.supply(req, &supply_buf[..count])?;
                    } else {
                        session.finish_input()?;
                    }
                }
            }
            ProcessStatus::Fault => return Err(session.fault().unwrap_or(SessionError::InvalidState)),
            _ => {}
        }
        let stamp = session.read_output(&mut out_block)?;
        if stamp.frames > 0 {
            rendered.extend_from_slice(&out_block[..stamp.frames * 2]);
            session.acknowledge(stamp.consumed(stamp.frames)?)?;
        }
    }
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decode::{decode_audio_file, write_test_wav};

    fn estimate_freq_zero_crossings(mono: &[f32], sample_rate: u32) -> f64 {
        // Measure over the steady middle region (skip 15% edges)
        let start = mono.len() / 6;
        let end = mono.len() - mono.len() / 6;
        let slice = &mono[start..end];
        let mut crossings = 0usize;
        let mut first_idx = None;
        let mut last_idx = 0usize;
        for i in 1..slice.len() {
            if slice[i - 1] <= 0.0 && slice[i] > 0.0 {
                if first_idx.is_none() {
                    first_idx = Some(i);
                }
                last_idx = i;
                crossings += 1;
            }
        }
        let cycles = crossings.saturating_sub(1);
        let span = last_idx.saturating_sub(first_idx.unwrap_or(0));
        if cycles == 0 || span == 0 {
            return 0.0;
        }
        cycles as f64 * sample_rate as f64 / span as f64
    }

    #[test]
    fn test_keylock_preserves_pitch_while_changing_tempo() {
        let sr = 44_100u32;
        let secs = 2usize;
        let frames = sr as usize * secs;
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.6;
            stereo.push(s);
            stereo.push(s);
        }

        let wav_path = std::env::temp_dir().join("rustdj_test_keylock_440.wav");
        write_test_wav(&wav_path, sr, &stereo).unwrap();
        let audio = decode_audio_file(&wav_path).unwrap();
        let _ = std::fs::remove_file(&wav_path);

        // Key Lock ON at +12% tempo (1.12x)
        let out_kl = render_for_test(&audio, 1.12, true).unwrap();
        let out_kl_frames = out_kl.len() / 2;
        let expected_frames = (frames as f64 / 1.12).round() as isize;
        assert!(
            ((out_kl_frames as isize) - expected_frames).abs() < 2500,
            "KeyLock frames={out_kl_frames}, expected≈{expected_frames}"
        );
        let mono_kl: Vec<f32> = out_kl.as_chunks::<2>().0.iter().map(|c| c[0]).collect();
        let freq_kl = estimate_freq_zero_crossings(&mono_kl, sr);
        assert!(
            (freq_kl - 440.0).abs() <= 8.0,
            "KeyLock ON deveria manter ~440 Hz, obteve {freq_kl:.2} Hz"
        );

        // Key Lock OFF (vinyl linked) at +12% tempo -> pitch rises to ~492.8 Hz
        let out_linked = render_for_test(&audio, 1.12, false).unwrap();
        let mono_linked: Vec<f32> = out_linked.as_chunks::<2>().0.iter().map(|c| c[0]).collect();
        let freq_linked = estimate_freq_zero_crossings(&mono_linked, sr);
        assert!(
            (freq_linked - 492.8).abs() <= 10.0,
            "KeyLock OFF deveria subir para ~492.8 Hz, obteve {freq_linked:.2} Hz"
        );
    }
}
