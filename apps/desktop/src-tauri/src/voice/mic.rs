//! Microphone pipeline: capture → APM (AEC3 + AGC) → noise suppression → LiveKit.
//!
//! One thread owns the capture stream and the APM. Every 10 ms frame it first feeds
//! the APM everything the speakers played since the last frame (the mixer's
//! [`OutputTap`]), then processes the microphone frame and hands it to the
//! [`NativeAudioSource`] of the published track. See
//! docs/decisions/0009-mic-processing-webrtc-apm.md.
//!
//! ```text
//! cpal input ──ring──► oc-mic thread: [resample to 48 kHz] ─► APM.process_stream ─► NativeAudioSource ─► Opus
//! mixer output ─tap──►               APM.process_reverse_stream (echo reference)
//! ```

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::native::apm::AudioProcessingModule;
use oc_audio::gate::{MicGate, Opener, DEFAULT_THRESHOLD_DB, MAX_THRESHOLD_DB, MIN_THRESHOLD_DB};
use oc_audio::meter::{rms_dbfs, SpeechDetector, SpeechDetectorConfig, SILENCE_DB};
use oc_audio::mixer::OutputTap;
use oc_audio::pcm::{f32_to_i16, i16_to_f32};
use oc_audio::resample::Resampler;
use oc_audio::ring::Consumer;

use crate::audio::devices::{talk_key_down, Alarm};
use crate::audio::input::{self, InputError};
use crate::audio::output::DeviceLatency;
use crate::voice::denoise::{self, Denoiser};

/// Upper bound on how long the thread sleeps if the driver stops calling back.
const WAKE_INTERVAL: Duration = Duration::from_millis(20);
/// If capture piles up beyond this many 10 ms frames (thread starved), older audio is
/// dropped: talking 200 ms late is worse than losing a few milliseconds once.
const MAX_CAPTURE_BACKLOG_FRAMES: usize = 8;
/// Same for the echo reference; AEC3 copes with gaps far better than with stale input.
const MAX_REFERENCE_BACKLOG_FRAMES: usize = 10;

/// Live level of the local voice after processing, for the user's own speaking ring.
#[derive(Debug, Default)]
pub struct LocalLevel {
    level_db: AtomicU32,
    speaking: AtomicBool,
    input_db: AtomicU32,
    open: AtomicBool,
}

impl LocalLevel {
    /// Level in dBFS and speech detector state of the last frame sent.
    #[must_use]
    pub fn get(&self) -> (f32, bool) {
        (
            f32::from_bits(self.level_db.load(Ordering::Relaxed)),
            self.speaking.load(Ordering::Relaxed),
        )
    }

    /// What the microphone hears in dBFS, gate or no gate, and whether the gate is open:
    /// the settings' bar next to the threshold.
    #[must_use]
    pub fn input(&self) -> (f32, bool) {
        (
            f32::from_bits(self.input_db.load(Ordering::Relaxed)),
            self.open.load(Ordering::Relaxed),
        )
    }

    fn set(&self, level_db: f32, speaking: bool) {
        self.level_db.store(level_db.to_bits(), Ordering::Relaxed);
        self.speaking.store(speaking, Ordering::Relaxed);
    }

    fn set_input(&self, input_db: f32, open: bool) {
        self.input_db.store(input_db.to_bits(), Ordering::Relaxed);
        self.open.store(open, Ordering::Relaxed);
    }
}

/// What the processing does to the microphone, as the settings have it (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Processing {
    noise_suppression: bool,
    /// The suppressor leaves some of the room (ADR-0123).
    gentle: bool,
    echo_cancellation: bool,
}

/// Echo cancellation → gain control → noise suppression (ADR-0123; ADR-0008 had the gain last).
/// The model hears quiet speech only once it is raised: below about −52 dBFS of speech it takes
/// the voice for silence and cuts it whole. One module does the echo, the high pass filter that
/// always works (ADR-0009) and the gain; where the model cannot work, WebRTC's suppressor too,
/// which the module runs before its gain. There is only ever one suppressor (ADR-0008). The SDK
/// chooses a module's settings only when creating it, so most new settings mean a new chain.
struct Chain {
    processing: Processing,
    module: AudioProcessingModule,
    denoiser: Option<Denoiser>,
    rate: i32,
    scratch: Vec<f32>,
}

impl Chain {
    fn new(processing: Processing, rate: u32) -> Self {
        Self::with_gain(processing, rate, true)
    }

    /// Without the gain control the tests see what the suppression takes away: the gain would
    /// raise what is left and hide it.
    fn with_gain(processing: Processing, rate: u32, gain: bool) -> Self {
        let denoiser = (processing.noise_suppression && rate == denoise::RATE)
            .then(|| Denoiser::new(processing.gentle))
            .and_then(|made| {
                made.map_err(|e| eprintln!("[oc-voice] suppressor: {e}"))
                    .ok()
            });
        let webrtc_suppressor = processing.noise_suppression && denoiser.is_none();
        Self {
            processing,
            module: AudioProcessingModule::new(
                processing.echo_cancellation,
                gain,
                true,
                webrtc_suppressor,
            ),
            denoiser,
            rate: i32::try_from(rate).unwrap_or(i32::MAX),
            scratch: vec![0.0; (rate / 100) as usize],
        }
    }

    /// Takes `wanted` without a new chain where it can: the strength of the model changes on the
    /// fly, so nothing restarts its adaptation. False: a new chain is needed.
    fn adjust(&mut self, wanted: Processing) -> bool {
        let same_modules = Processing {
            gentle: self.processing.gentle,
            ..wanted
        } == self.processing;
        if same_modules {
            if let Some(denoiser) = self.denoiser.as_mut() {
                denoiser.set_gentle(wanted.gentle);
            }
            self.processing = wanted;
        }
        same_modules
    }

    /// What the loudspeakers just played. Without the echo cancellation it has no use.
    fn reference(&mut self, reference: &mut Frame) -> Result<(), String> {
        if !self.processing.echo_cancellation {
            return Ok(());
        }
        self.module
            .process_reverse_stream(&mut reference.i16, reference.rate_i32, 1)
            .map_err(|e| e.message)
    }

    fn process(&mut self, mic: &mut Frame, delay_ms: i32) -> Result<(), String> {
        let _ = self.module.set_stream_delay_ms(delay_ms);
        self.module
            .process_stream(&mut mic.i16, self.rate, 1)
            .map_err(|e| e.message)?;
        if let Some(denoiser) = self.denoiser.as_mut() {
            i16_to_f32(&mic.i16, &mut mic.f32);
            denoiser.process(&mut mic.f32, &mut self.scratch)?;
            f32_to_i16(&mic.f32, &mut mic.i16);
        }
        Ok(())
    }
}

/// How the microphone is set, from the settings and the key. One for the engine's life: every
/// microphone it opens reads it. Lock-free: the audio thread reads it each frame.
#[derive(Debug)]
pub struct MicControl {
    noise_suppression: AtomicBool,
    gentle: AtomicBool,
    echo_cancellation: AtomicBool,
    key_mode: AtomicBool,
    /// The talk key's code; 0 is none, no key has it.
    talk_key: AtomicU16,
    threshold_db: AtomicU32,
}

impl Default for MicControl {
    fn default() -> Self {
        Self {
            noise_suppression: AtomicBool::new(true),
            gentle: AtomicBool::new(false),
            echo_cancellation: AtomicBool::new(true),
            key_mode: AtomicBool::new(false),
            talk_key: AtomicU16::new(0),
            threshold_db: AtomicU32::new(DEFAULT_THRESHOLD_DB.to_bits()),
        }
    }
}

impl MicControl {
    pub fn set_processing(&self, noise_suppression: bool, echo_cancellation: bool) {
        self.noise_suppression
            .store(noise_suppression, Ordering::Relaxed);
        self.echo_cancellation
            .store(echo_cancellation, Ordering::Relaxed);
    }

    /// The suppressor leaves some of the room (ADR-0123).
    pub fn set_gentle(&self, gentle: bool) {
        self.gentle.store(gentle, Ordering::Relaxed);
    }

    fn processing(&self) -> Processing {
        Processing {
            noise_suppression: self.noise_suppression.load(Ordering::Relaxed),
            gentle: self.gentle.load(Ordering::Relaxed),
            echo_cancellation: self.echo_cancellation.load(Ordering::Relaxed),
        }
    }

    pub fn set_key_mode(&self, key_mode: bool) {
        self.key_mode.store(key_mode, Ordering::Relaxed);
    }

    pub fn set_talk_key(&self, code: Option<u16>) {
        self.talk_key.store(code.unwrap_or(0), Ordering::Relaxed);
    }

    /// The threshold, held to what is offered: it may come from an edited file.
    pub fn set_threshold(&self, db: f32) {
        // `clamp` keeps NaN, and NaN would keep the gate shut for good.
        let db = if db.is_nan() {
            DEFAULT_THRESHOLD_DB
        } else {
            db.clamp(MIN_THRESHOLD_DB, MAX_THRESHOLD_DB)
        };
        self.threshold_db.store(db.to_bits(), Ordering::Relaxed);
    }

    /// What opens the gate now; `is_down` tells whether a key is held.
    fn opener(&self, is_down: impl Fn(u16) -> bool) -> Opener {
        if self.key_mode.load(Ordering::Relaxed) {
            let key = self.talk_key.load(Ordering::Relaxed);
            Opener::Key {
                down: key != 0 && is_down(key),
            }
        } else {
            Opener::Voice {
                threshold_db: f32::from_bits(self.threshold_db.load(Ordering::Relaxed)),
            }
        }
    }
}

/// Home of the output tap while no pipeline uses it.
///
/// A pipeline borrows the tap through a [`TapLease`] whose `Drop` puts it back, so it
/// returns however the pipeline ends — stopped, failed to open the device, cancelled
/// mid-join, or panicked (`Drop` runs during unwinding). Without this, one failure would
/// leave the engine without an echo reference until restart.
pub type TapSlot = Arc<Mutex<Option<OutputTap>>>;

struct TapLease {
    slot: TapSlot,
    tap: Option<OutputTap>,
}

impl TapLease {
    fn take(slot: &TapSlot) -> Option<Self> {
        let tap = lock_slot(slot).take()?;
        Some(Self {
            slot: Arc::clone(slot),
            tap: Some(tap),
        })
    }

    fn tap(&mut self) -> &mut OutputTap {
        self.tap
            .as_mut()
            .expect("tap is present until the lease drops")
    }

    /// Moves to the tap of a new output, if the engine has left one in the slot.
    fn renew(&mut self) -> bool {
        match lock_slot(&self.slot).take() {
            Some(tap) => {
                self.tap = Some(tap);
                true
            }
            None => false,
        }
    }
}

impl Drop for TapLease {
    fn drop(&mut self) {
        if let Some(tap) = self.tap.take() {
            // A tap in the slot is newer than this one.
            lock_slot(&self.slot).get_or_insert(tap);
        }
    }
}

/// Leaves the tap of a new output: the running pipeline moves to it, or the next one takes it.
pub fn install_tap(slot: &TapSlot, tap: OutputTap) {
    *lock_slot(slot) = Some(tap);
}

fn lock_slot(slot: &TapSlot) -> MutexGuard<'_, Option<OutputTap>> {
    // An `Option` cannot be left half-updated, so a poisoned lock is still usable.
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running microphone pipeline. Stopping or dropping it closes the device and returns
/// the output tap to its [`TapSlot`].
pub struct MicPipeline {
    source: NativeAudioSource,
    device_name: String,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    level: Arc<LocalLevel>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    level: Arc<LocalLevel>,
    control: Arc<MicControl>,
}

impl MicPipeline {
    /// Opens the named microphone (the system's if there is no such device now) and starts
    /// processing, borrowing the tap in `taps`.
    ///
    /// # Errors
    /// If the tap is in use by another pipeline or the microphone cannot be opened.
    pub fn start(
        device: Option<String>,
        taps: &TapSlot,
        output_latency: DeviceLatency,
        muted: bool,
        control: Arc<MicControl>,
        alarm: Arc<Alarm>,
    ) -> Result<Self, String> {
        let lease = TapLease::take(taps).ok_or(oc_i18n::tr!(
            "микрофон уже используется другим каналом",
            "the microphone is already used by another channel"
        ))?;
        let shared = Shared {
            muted: Arc::new(AtomicBool::new(muted)),
            stop: Arc::new(AtomicBool::new(false)),
            level: Arc::new(LocalLevel::default()),
            control,
        };
        let (muted, stop, level) = (
            Arc::clone(&shared.muted),
            Arc::clone(&shared.stop),
            Arc::clone(&shared.level),
        );
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Started, String>>();
        let thread = thread::Builder::new()
            .name("oc-mic".into())
            .spawn(move || {
                run(
                    device.as_deref(),
                    lease,
                    &output_latency,
                    &shared,
                    &alarm,
                    &ready_tx,
                );
            })
            .map_err(|e| {
                oc_i18n::trf!(
                    "не удалось запустить поток микрофона: {e}",
                    "couldn’t start the microphone thread: {e}"
                )
            })?;
        match ready_rx.recv() {
            Ok(Ok(started)) => Ok(Self {
                source: started.source,
                device_name: started.device_name,
                muted,
                stop,
                level,
                thread: Some(thread),
            }),
            Ok(Err(message)) => {
                join(thread);
                Err(message)
            }
            // The thread ended without answering: it panicked (logged by `join`).
            Err(_) => {
                join(thread);
                Err(oc_i18n::tr!(
                    "поток микрофона аварийно завершился",
                    "the microphone thread crashed"
                )
                .into())
            }
        }
    }

    /// Source of the published microphone track.
    #[must_use]
    pub fn source(&self) -> NativeAudioSource {
        self.source.clone()
    }

    /// The device it opened.
    #[must_use]
    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Stops sending audio (processing keeps running so the echo canceller stays
    /// converged and unmuting is instant).
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Level of the local voice.
    #[must_use]
    pub fn level(&self) -> Arc<LocalLevel> {
        Arc::clone(&self.level)
    }

    /// Closes the microphone; the tap is back in its slot when this returns.
    pub fn stop(mut self) {
        self.halt();
    }

    /// The same for a pipeline still in its place: a new one needs the tap before it can
    /// replace this one. Nothing more comes out of it.
    pub fn halt(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stop.store(true, Ordering::Relaxed);
            thread.thread().unpark();
            join(thread);
        }
    }
}

impl Drop for MicPipeline {
    fn drop(&mut self) {
        self.halt();
    }
}

/// What a pipeline's thread answers when it is up.
struct Started {
    source: NativeAudioSource,
    device_name: String,
}

/// Waits for the pipeline thread. A panic there is a bug: it is logged loudly, but the
/// caller (a UI command) carries on — the lease has already returned the tap.
fn join(thread: JoinHandle<()>) {
    if let Err(panic) = thread.join() {
        let message = panic
            .downcast_ref::<&str>()
            .map(ToString::to_string)
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".into());
        eprintln!("[oc-voice] BUG: microphone thread panicked: {message}");
    }
}

/// Buffers for one direction of 10 ms frames.
struct Frame {
    f32: Vec<f32>,
    i16: Vec<i16>,
    rate: u32,
    /// The same rate as libwebrtc's C API takes it.
    rate_i32: i32,
}

impl Frame {
    fn new(rate: u32) -> Self {
        let len = (rate / 100) as usize;
        Self {
            f32: vec![0.0; len],
            i16: vec![0; len],
            rate,
            rate_i32: i32::try_from(rate).expect("sample rate fits in i32"),
        }
    }

    fn len(&self) -> usize {
        self.f32.len()
    }
}

fn run(
    device: Option<&str>,
    mut lease: TapLease,
    output_latency: &DeviceLatency,
    shared: &Shared,
    alarm: &Arc<Alarm>,
    ready: &mpsc::Sender<Result<Started, String>>,
) {
    let mut capture = match input::open(device, thread::current(), alarm) {
        Ok(capture) => capture,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    eprintln!(
        "[oc-voice] microphone: {} @ {} Hz",
        capture.device_name, capture.sample_rate
    );
    // From here on everything runs at 48 kHz, whatever the device records at (ADR-0088).
    let Some(mut voice) = AtVoiceRate::new(capture.sample_rate) else {
        let _ = ready.send(Err(InputError::UnsupportedFormat.to_string()));
        return;
    };

    // Processing is ours (APM below); the source must not run its own.
    let options = AudioSourceOptions {
        echo_cancellation: false,
        noise_suppression: false,
        auto_gain_control: false,
    };
    // Queue 0: frames go straight to the encoder, no extra buffering latency.
    let source = NativeAudioSource::new(options, VOICE_RATE, 1, 0);
    let _ = ready.send(Ok(Started {
        source: source.clone(),
        device_name: capture.device_name.clone(),
    }));

    let mut chain = Chain::new(shared.control.processing(), VOICE_RATE);
    let mut mic = Frame::new(VOICE_RATE);
    // An output rate that does not give whole 10 ms frames (very rare) means no echo
    // reference; everything else still works.
    let mut reference = reference_frame(lease.tap());
    let mut detector = SpeechDetector::new(SpeechDetectorConfig::voice(VOICE_RATE));
    let mut gate = MicGate::new(VOICE_RATE);
    let mut reported_error = false;
    let mut report = |what: &str, e: &dyn std::fmt::Display| {
        if !reported_error {
            eprintln!("[oc-voice] {what}: {e}");
            reported_error = true;
        }
    };

    while !shared.stop.load(Ordering::Relaxed) {
        thread::park_timeout(WAKE_INTERVAL);

        if lease.renew() {
            reference = reference_frame(lease.tap());
        }
        let tap = lease.tap();

        let backlog = voice.available(&mut capture.samples);
        if backlog > mic.len() * MAX_CAPTURE_BACKLOG_FRAMES {
            voice.skip(&mut capture.samples, backlog - mic.len());
        }

        while voice.available(&mut capture.samples) >= mic.len() {
            // A switch in the settings: a new chain starts its adaptation over, and that is
            // heard for a moment only when someone flips it. The strength needs none.
            let wanted = shared.control.processing();
            if wanted != chain.processing && !chain.adjust(wanted) {
                chain = Chain::new(wanted, VOICE_RATE);
            }

            if let Some(reference) = reference.as_mut() {
                tap.discard_older_than(reference.len() * MAX_REFERENCE_BACKLOG_FRAMES);
                while tap.available() >= reference.len() {
                    tap.read(&mut reference.f32);
                    f32_to_i16(&reference.f32, &mut reference.i16);
                    if let Err(e) = chain.reference(reference) {
                        report("echo reference", &e);
                    }
                }
            }

            voice.pop(&mut capture.samples, &mut mic.f32);
            f32_to_i16(&mic.f32, &mut mic.i16);
            let delay = output_latency.ms() + capture.latency.ms();
            let delay = i32::try_from(delay).unwrap_or(i32::MAX);
            if let Err(e) = chain.process(&mut mic, delay) {
                report("processing", &e);
            }

            // Before the mute: the settings' bar shows the voice with the microphone off too.
            i16_to_f32(&mic.i16, &mut mic.f32);
            let input = rms_dbfs(&mic.f32);
            let opener = shared.control.opener(talk_key_down);
            let open = gate.update(opener, input, mic.len() as u32);
            shared.level.set_input(input, open);

            if shared.muted.load(Ordering::Relaxed) {
                detector.reset();
                shared.level.set(SILENCE_DB, false);
                continue;
            }
            // Others' rings go by what reaches them, so yours does too.
            let level = if open { input } else { SILENCE_DB };
            let speaking = detector.update(level, mic.len() as u32);
            shared.level.set(level, speaking);
            gate.apply(&mut mic.i16);

            let frame = AudioFrame {
                data: Cow::Borrowed(&mic.i16),
                sample_rate: mic.rate,
                num_channels: 1,
                samples_per_channel: mic.len() as u32,
            };
            // With queue 0 this completes synchronously; no runtime is needed to drive it.
            if let Err(e) = tauri::async_runtime::block_on(source.capture_frame(&frame)) {
                report("send", &e.message);
            }
        }
    }
    drop(capture);
    // `lease` drops here and puts the tap back.
}

/// The rate the whole microphone path runs at: Opus's and the noise model's (ADR-0073, 0088).
const VOICE_RATE: u32 = denoise::RATE;

/// The microphone at [`VOICE_RATE`]: straight from the ring when the device records at it,
/// through a [`Resampler`] otherwise, so the noise model works with every microphone (ADR-0088).
struct AtVoiceRate {
    resampler: Option<Resampler>,
    /// What the device gave, before conversion.
    raw: Vec<f32>,
    /// Converted and not yet taken.
    ready: Vec<f32>,
}

impl AtVoiceRate {
    /// `None` for a rate the resampler refuses (none of the usual ones).
    fn new(device_rate: u32) -> Option<Self> {
        let resampler = if device_rate == VOICE_RATE {
            None
        } else {
            Some(Resampler::new(device_rate, VOICE_RATE)?)
        };
        Some(Self {
            resampler,
            raw: Vec::new(),
            ready: Vec::new(),
        })
    }

    /// Samples at the voice rate there are to take; converts whatever the device gave.
    fn available(&mut self, ring: &mut Consumer) -> usize {
        let Some(resampler) = self.resampler.as_mut() else {
            return ring.available();
        };
        let fresh = ring.available();
        if fresh > 0 {
            self.raw.resize(fresh, 0.0);
            let got = ring.pop_slice(&mut self.raw);
            resampler.process(&self.raw[..got], &mut self.ready);
        }
        self.ready.len()
    }

    /// Drops the `n` oldest samples (at the voice rate).
    fn skip(&mut self, ring: &mut Consumer, n: usize) {
        if self.resampler.is_none() {
            ring.skip(n);
        } else {
            self.ready.drain(..n.min(self.ready.len()));
        }
    }

    /// Fills `out`; [`Self::available`] said there is enough.
    fn pop(&mut self, ring: &mut Consumer, out: &mut [f32]) {
        if self.resampler.is_none() {
            ring.pop_slice(out);
        } else {
            out.copy_from_slice(&self.ready[..out.len()]);
            self.ready.drain(..out.len());
        }
    }
}

/// A frame to read `tap` into, from now on: whatever was played before is irrelevant to this
/// microphone. `None` means no echo reference, and everything else still works.
fn reference_frame(tap: &mut OutputTap) -> Option<Frame> {
    let rate = tap.sample_rate();
    tap.discard_older_than(0);
    let usable = rate.is_multiple_of(100);
    if !usable {
        eprintln!("[oc-voice] output rate {rate} Hz: echo cancellation disabled");
    }
    usable.then(|| Frame::new(rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc_audio::mixer::{mixer, MixerConfig};
    use oc_audio::ring::ring_buffer;

    /// ADR-0088: a 44.1 kHz microphone comes out as 48 kHz frames, the same 10 ms each.
    #[test]
    fn a_microphone_at_another_rate_gives_voice_rate_frames() {
        let (mut device, mut ring) = ring_buffer(44_100);
        let mut voice = AtVoiceRate::new(44_100).expect("a usual rate");
        let mut frame = vec![0.0; (VOICE_RATE / 100) as usize];
        let mut frames = 0;
        for _ in 0..100 {
            device.push_slice(&[0.25; 441]);
            while voice.available(&mut ring) >= frame.len() {
                voice.pop(&mut ring, &mut frame);
                frames += 1;
            }
        }
        assert!((99..=100).contains(&frames), "{frames} frames for a second");
        assert!(
            frame.iter().all(|&x| (x - 0.25).abs() < 1e-3),
            "a steady level stays"
        );

        assert!(
            AtVoiceRate::new(VOICE_RATE).unwrap().resampler.is_none(),
            "48 kHz goes straight"
        );
    }

    /// Ten seconds of the chain's work on noise, in 10 ms frames; the level of the last second,
    /// dBFS. `echo`: the noise is what a loudspeaker plays, and the microphone hears it 50 ms later.
    fn level_after(processing: Processing, rate: u32, echo: bool) -> f32 {
        const ECHO_FRAMES: usize = 5;
        let mut chain = Chain::with_gain(processing, rate, false);
        let mut noise = 0x1234_5678_u32;
        let mut played = vec![vec![0_i16; (rate / 100) as usize]; ECHO_FRAMES + 1];
        let mut mic = Frame::new(rate);
        let mut reference = Frame::new(rate);
        let mut out = Vec::new();
        for index in 0..1000 {
            let newest = index % played.len();
            for sample in &mut played[newest] {
                // A fixed sequence, so that the test is the same each time.
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                *sample = i16::try_from(i32::try_from(noise >> 16).unwrap() - 32_768).unwrap() / 8;
            }
            mic.i16.copy_from_slice(&played[newest]);
            if echo {
                reference.i16.copy_from_slice(&played[newest]);
                chain.reference(&mut reference).unwrap();
                mic.i16.copy_from_slice(&played[(index + 1) % played.len()]);
            }
            chain.process(&mut mic, 50).unwrap();
            if index >= 900 {
                out.extend(mic.i16.iter().map(|&s| f32::from(s) / 32_768.0));
            }
        }
        rms_dbfs(&out)
    }

    #[test]
    fn the_noise_switch_reaches_the_model() {
        let with = |noise_suppression| Processing {
            noise_suppression,
            gentle: false,
            echo_cancellation: false,
        };
        let on = level_after(with(true), denoise::RATE, false);
        let off = level_after(with(false), denoise::RATE, false);
        assert!(on < off - 20.0, "with {on} dB, without {off} dB");
    }

    #[test]
    fn where_the_model_cannot_work_webrtc_suppresses() {
        let with = |noise_suppression| Processing {
            noise_suppression,
            gentle: false,
            echo_cancellation: false,
        };
        assert!(Chain::new(with(true), 16_000).denoiser.is_none());
        assert!(Chain::new(with(true), denoise::RATE).denoiser.is_some());
        assert!(Chain::new(with(false), denoise::RATE).denoiser.is_none());
        let on = level_after(with(true), 16_000, false);
        let off = level_after(with(false), 16_000, false);
        assert!(on < off - 6.0, "with {on} dB, without {off} dB");
    }

    #[test]
    fn the_echo_switch_reaches_the_module() {
        let with = |echo_cancellation| Processing {
            noise_suppression: false,
            gentle: false,
            echo_cancellation,
        };
        let on = level_after(with(true), denoise::RATE, true);
        let off = level_after(with(false), denoise::RATE, true);
        assert!(on < off - 6.0, "with {on} dB, without {off} dB");
    }

    /// Something close enough to speech for the networks that look for it: a voice whose pitch
    /// wanders, vowels that change every syllable (three formants each), a hiss between words.
    fn speech(seconds: usize) -> Vec<f32> {
        use crate::voice::denoise::tests::noise;
        use std::f32::consts::TAU;
        // a, i, u, e, o: the first three formants, Hz.
        const VOWELS: [[f32; 3]; 5] = [
            [730.0, 1090.0, 2440.0],
            [270.0, 2290.0, 3010.0],
            [300.0, 870.0, 2240.0],
            [530.0, 1840.0, 2480.0],
            [570.0, 840.0, 2410.0],
        ];
        let rate = 48_000.0;
        let mut phase = 0.0_f32;
        (0..seconds * 48_000)
            .map(|i| {
                let t = i as f32 / rate;
                let syllable = (t / 0.22) as usize;
                let within = (t / 0.22).fract();
                // Every fifth syllable is a pause with a hiss at its start, like an "s".
                if syllable % 5 == 4 {
                    return if within < 0.4 { 0.02 * noise(i) } else { 0.0 };
                }
                let pitch = 120.0 + 25.0 * (TAU * 0.6 * t).sin() + 10.0 * (TAU * 2.3 * t).sin();
                phase = (phase + pitch / rate).fract();
                let formants = VOWELS[(syllable * 3 + syllable / 5) % VOWELS.len()];
                let envelope = (std::f32::consts::PI * within).sin().powf(0.6);
                let tone: f32 = (1..=30)
                    .map(|k| {
                        let f = k as f32 * pitch;
                        let shape: f32 = formants
                            .iter()
                            .zip([1.0, 0.5, 0.25])
                            .map(|(&fm, gain)| gain / (1.0 + ((f - fm) / 90.0).powi(2)))
                            .sum();
                        shape * (TAU * k as f32 * phase).sin() / k as f32
                    })
                    .sum();
                0.3 * envelope * tone
            })
            .collect()
    }

    /// Ten seconds of [`speech`] `db` quieter, through the chain; the level of the last four, dBFS.
    /// The gain takes seconds to find a voice, as it would at the start of a call.
    fn quiet_voice_after(gain: bool, db: f32) -> f32 {
        let processing = Processing {
            noise_suppression: true,
            gentle: false,
            echo_cancellation: false,
        };
        let speech = speech(10);
        let mut chain = Chain::with_gain(processing, denoise::RATE, gain);
        let scale = 10_f32.powf(-db / 20.0);
        let mut mic = Frame::new(denoise::RATE);
        let mut out = Vec::new();
        for (index, chunk) in speech.as_chunks::<480>().0.iter().enumerate() {
            for (sample, x) in mic.f32.iter_mut().zip(chunk) {
                *sample = x * scale;
            }
            f32_to_i16(&mic.f32, &mut mic.i16);
            chain.process(&mut mic, 0).unwrap();
            if index >= 600 {
                out.extend(mic.i16.iter().map(|&s| f32::from(s) / 32_768.0));
            }
        }
        rms_dbfs(&out)
    }

    /// The model takes a quiet voice for silence and cuts it whole; the gain before it raises
    /// the voice to where the model hears it (ADR-0123).
    #[test]
    fn a_quiet_voice_is_raised_before_the_model_and_kept() {
        let kept = quiet_voice_after(true, 30.0);
        let cut = quiet_voice_after(false, 30.0);
        // The voice goes in at about −55 dBFS; with the gain first it comes out near −33.
        assert!(kept > -40.0, "with the gain first {kept} dB");
        assert!(cut < -80.0, "without it {cut} dB");
    }

    /// Only the strength changes on the fly; anything else needs a new chain.
    #[test]
    fn the_strength_needs_no_new_chain() {
        let full = Processing {
            noise_suppression: true,
            gentle: false,
            echo_cancellation: true,
        };
        let mut chain = Chain::new(full, denoise::RATE);
        let gentle = Processing {
            gentle: true,
            ..full
        };
        assert!(chain.adjust(gentle));
        assert_eq!(chain.processing, gentle);
        assert!(!chain.adjust(Processing {
            echo_cancellation: false,
            ..gentle
        }));
        assert!(!chain.adjust(Processing {
            noise_suppression: false,
            ..gentle
        }));
        assert_eq!(chain.processing, gentle, "left for a new chain");
    }

    #[test]
    fn everything_is_on_until_the_settings_say_otherwise() {
        let control = MicControl::default();
        assert_eq!(
            control.processing(),
            Processing {
                noise_suppression: true,
                gentle: false,
                echo_cancellation: true,
            }
        );
        control.set_processing(false, true);
        control.set_gentle(true);
        assert!(!control.processing().noise_suppression);
        assert!(control.processing().gentle);
        assert!(control.processing().echo_cancellation);
    }

    fn slot() -> TapSlot {
        let (_control, mut core) = mixer::<u8>(MixerConfig::default_48k_stereo());
        Arc::new(Mutex::new(Some(core.tap_output(10))))
    }

    #[test]
    fn the_control_says_what_opens_the_gate() {
        let control = MicControl::default();
        control.set_threshold(-30.0);
        assert_eq!(
            control.opener(|_| true),
            Opener::Voice {
                threshold_db: -30.0
            }
        );

        control.set_key_mode(true);
        assert_eq!(
            control.opener(|_| true),
            Opener::Key { down: false },
            "no key is assigned, and nothing opens it"
        );
        control.set_talk_key(Some(0x56));
        assert_eq!(control.opener(|_| false), Opener::Key { down: false });
        assert_eq!(
            control.opener(|key| key == 0x56),
            Opener::Key { down: true }
        );
        assert_eq!(
            control.opener(|key| key == 0x57),
            Opener::Key { down: false },
            "another key"
        );
    }

    #[test]
    fn a_threshold_from_an_edited_file_stays_among_those_offered() {
        let threshold = |db: f32| {
            let control = MicControl::default();
            control.set_threshold(db);
            control.opener(|_| false)
        };
        for (given, kept) in [
            (0.0, MAX_THRESHOLD_DB),
            (-200.0, MIN_THRESHOLD_DB),
            (f32::NAN, DEFAULT_THRESHOLD_DB),
        ] {
            assert_eq!(threshold(given), Opener::Voice { threshold_db: kept });
        }
    }

    #[test]
    fn lease_is_exclusive_and_returns_the_tap_on_drop() {
        let slot = slot();
        let lease = TapLease::take(&slot).expect("tap available");
        assert!(lock_slot(&slot).is_none(), "borrowed while leased");
        assert!(
            TapLease::take(&slot).is_none(),
            "a second pipeline cannot take it"
        );
        drop(lease);
        assert!(lock_slot(&slot).is_some(), "back after the lease ends");
    }

    #[test]
    fn a_lease_moves_to_the_tap_of_a_new_output() {
        let slot = slot();
        let mut lease = TapLease::take(&slot).unwrap();
        assert!(!lease.renew(), "nothing new yet");

        let (_control, mut core) = mixer::<u8>(MixerConfig {
            sample_rate: 44_100,
            ..MixerConfig::default_48k_stereo()
        });
        install_tap(&slot, core.tap_output(10));
        assert!(lease.renew());
        assert_eq!(lease.tap().sample_rate(), 44_100);
        drop(lease);
        assert_eq!(
            lock_slot(&slot).as_ref().map(OutputTap::sample_rate),
            Some(44_100),
            "back in the slot goes the new one"
        );
    }

    #[test]
    fn a_tap_left_for_the_next_pipeline_is_not_overwritten_by_the_old_one() {
        let slot = slot();
        let lease = TapLease::take(&slot).unwrap();
        let (_control, mut core) = mixer::<u8>(MixerConfig {
            sample_rate: 44_100,
            ..MixerConfig::default_48k_stereo()
        });
        install_tap(&slot, core.tap_output(10));
        drop(lease);
        assert_eq!(
            lock_slot(&slot).as_ref().map(OutputTap::sample_rate),
            Some(44_100)
        );
    }

    #[test]
    fn tap_survives_a_panicking_pipeline_thread() {
        let slot = slot();
        let lease = TapLease::take(&slot).unwrap();
        let thread = thread::spawn(move || {
            let _lease = lease;
            panic!("simulated pipeline bug");
        });
        join(thread); // logs, does not propagate
        assert!(lock_slot(&slot).is_some(), "unwinding returned the tap");
        assert!(
            TapLease::take(&slot).is_some(),
            "the next channel can use it"
        );
    }
}
