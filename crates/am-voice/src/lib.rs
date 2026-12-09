//! Proximity voice without sound devices: everything between the
//! microphone's samples and the datagrams, and between the datagrams and
//! the speakers' samples. The client DLL owns the devices and the
//! connection and calls into this; tests drive it with made-up sound.
//!
//! Sending ([`Capture`]): device samples are mixed down to mono, resampled
//! to 48 kHz, cut into 20 ms frames and, while the player transmits
//! (push-to-talk held, or open mic and the voice gate open), Opus-coded
//! into numbered [`VoiceFrame`]s. Nothing is kept: a frame not sent is
//! dropped.
//!
//! Hearing ([`Mixer`]): each talker gets a [`jitter::JitterBuffer`] and an
//! Opus decoder; every 20 ms the mixer takes one frame from each, at a
//! volume the caller gives (from the distance, see [`proximity_gain`]),
//! and sums them.

use std::collections::HashMap;

use am_protocol::{PlayerId, VoiceFrame};

pub mod codec;
pub mod jitter;
pub mod resample;

/// Samples a second on the wire.
pub const RATE: u32 = 48_000;
/// Samples in a frame (20 ms).
pub const FRAME: usize = 960;
/// A talker is "talking" this long after its last frame arrived.
pub const TALKING_HOLD_MS: u64 = 300;
/// A silent talker's decoder is freed after this.
const FORGET_MS: u64 = 10_000;

/// Volume for a talker `distance` metres away heard up to `range`: full
/// close by, falling smoothly to nothing at the range's edge.
pub fn proximity_gain(distance: f32, range: f32) -> f32 {
    if range.is_nan() || range <= 0.0 || !distance.is_finite() {
        return 0.0;
    }
    let t = (distance / range).clamp(0.0, 1.0);
    let g = 1.0 - t * t;
    g * g
}

pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Whether to send what the microphone hears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transmit {
    /// Push-to-talk is not held (or voice is off): send nothing.
    Off,
    /// Push-to-talk held: send every frame.
    On,
    /// Open mic: send while the voice gate hears speech.
    Gated,
}

/// The open-mic gate: opens on a frame louder than the threshold, stays
/// open a moment after the last loud one so word ends are not cut.
#[derive(Debug, Clone)]
pub struct Gate {
    /// RMS level that opens the gate (0.01 is about -40 dBFS).
    pub threshold: f32,
    hold: u32,
}

/// Frames the gate stays open after the last loud one (300 ms).
const GATE_HOLD: u32 = 15;

impl Default for Gate {
    fn default() -> Self {
        Self {
            threshold: 0.01,
            hold: 0,
        }
    }
}

impl Gate {
    pub fn open(&mut self, frame: &[f32; FRAME]) -> bool {
        if rms(frame) >= self.threshold {
            self.hold = GATE_HOLD;
            return true;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return true;
        }
        false
    }
}

pub fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

/// The sending side: device samples in, voice frames out.
pub struct Capture {
    channels: usize,
    resampler: resample::Resampler,
    mono: Vec<f32>,
    pending: Vec<f32>,
    encoder: codec::Encoder,
    seq: u32,
    pub gate: Gate,
    /// Multiplies the microphone's level before coding.
    pub gain: f32,
    /// Whether the last frame was sent (for the on-screen indicator).
    sending: bool,
}

impl Capture {
    pub fn new(device_rate: u32, channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            resampler: resample::Resampler::new(device_rate, RATE),
            mono: Vec::new(),
            pending: Vec::with_capacity(FRAME * 2),
            encoder: codec::Encoder::new(),
            seq: 0,
            gate: Gate::default(),
            gain: 1.0,
            sending: false,
        }
    }

    /// Takes interleaved device samples; returns the frames to send.
    pub fn push(&mut self, interleaved: &[f32], transmit: Transmit) -> Vec<VoiceFrame> {
        self.mono.clear();
        resample::downmix(interleaved, self.channels, &mut self.mono);
        self.resampler.process(&self.mono, &mut self.pending);
        let mut out = Vec::new();
        let whole = self.pending.len() / FRAME * FRAME;
        for chunk in self.pending[..whole].as_chunks::<FRAME>().0 {
            let mut frame: [f32; FRAME] = *chunk;
            for s in &mut frame {
                *s = (*s * self.gain).clamp(-1.0, 1.0);
            }
            let send = match transmit {
                Transmit::Off => false,
                Transmit::On => true,
                Transmit::Gated => self.gate.open(&frame),
            };
            self.sending = send;
            if !send {
                continue;
            }
            if let Some(data) = self.encoder.encode(&frame) {
                self.seq = self.seq.wrapping_add(1);
                out.push(VoiceFrame {
                    seq: self.seq,
                    data,
                });
            }
        }
        self.pending.drain(..whole);
        if transmit == Transmit::Off {
            self.sending = false;
        }
        out
    }

    /// Whether the player's voice is going out now.
    pub fn sending(&self) -> bool {
        self.sending
    }
}

struct Talker {
    jitter: jitter::JitterBuffer,
    decoder: codec::Decoder,
    /// The volume of the last frame mixed (ramped from, so changes do not
    /// click).
    gain: f32,
    last_heard_ms: u64,
}

/// The hearing side: frames from other players in, one mixed frame out
/// every 20 ms.
#[derive(Default)]
pub struct Mixer {
    talkers: HashMap<PlayerId, Talker>,
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn received(&mut self, from: PlayerId, frame: VoiceFrame, now_ms: u64) {
        if !frame.valid() {
            return;
        }
        let t = self.talkers.entry(from).or_insert_with(|| Talker {
            jitter: jitter::JitterBuffer::new(),
            decoder: codec::Decoder::new(),
            gain: 0.0,
            last_heard_ms: now_ms,
        });
        t.last_heard_ms = now_ms;
        t.jitter.insert(frame.seq, frame.data);
    }

    /// Whether a frame from `who` arrived in the last [`TALKING_HOLD_MS`].
    pub fn talking(&self, who: PlayerId, now_ms: u64) -> bool {
        self.talkers
            .get(&who)
            .is_some_and(|t| now_ms.saturating_sub(t.last_heard_ms) <= TALKING_HOLD_MS)
    }

    /// Everyone talking now.
    pub fn talkers(&self, now_ms: u64) -> Vec<PlayerId> {
        let mut v: Vec<PlayerId> = self
            .talkers
            .keys()
            .copied()
            .filter(|id| self.talking(*id, now_ms))
            .collect();
        v.sort_unstable();
        v
    }

    /// Every talker with a stream (talking now or lately).
    pub fn ids(&self) -> Vec<PlayerId> {
        self.talkers.keys().copied().collect()
    }

    pub fn forget(&mut self, who: PlayerId) {
        self.talkers.remove(&who);
    }

    /// The next 20 ms of everyone's voice, each at `gain(id)` (0 silences a
    /// talker; its frames are still taken so it stays in time). `None`
    /// when nobody is playing.
    pub fn mix(&mut self, now_ms: u64, gain: impl Fn(PlayerId) -> f32) -> Option<[f32; FRAME]> {
        self.talkers
            .retain(|_, t| now_ms.saturating_sub(t.last_heard_ms) < FORGET_MS);
        let mut sum = [0.0f32; FRAME];
        let mut any = false;
        let mut voice = [0.0f32; FRAME];
        for (id, t) in &mut self.talkers {
            match t.jitter.pop() {
                jitter::Pop::Frame(data) => t.decoder.decode(&data, &mut voice),
                jitter::Pop::Lost => t.decoder.conceal(&mut voice),
                jitter::Pop::Silent => {
                    t.gain = 0.0;
                    continue;
                }
            }
            let target = gain(*id).clamp(0.0, 4.0);
            let from = t.gain;
            t.gain = target;
            if from == 0.0 && target == 0.0 {
                continue;
            }
            any = true;
            for (i, (s, v)) in sum.iter_mut().zip(&voice).enumerate() {
                let g = from + (target - from) * (i as f32 / FRAME as f32);
                *s += v * g;
            }
        }
        if !any {
            return None;
        }
        for s in &mut sum {
            *s = soft_clip(*s);
        }
        Some(sum)
    }
}

/// Keeps a loud sum inside -1..1 without the harsh edge of a hard clip;
/// quiet samples pass unchanged.
fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    if x.abs() <= KNEE {
        x
    } else {
        let over = x.abs() - KNEE;
        x.signum() * (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_block(rate: u32, channels: usize, start: usize, len: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for i in start..start + len {
            let v = 0.3 * (2.0 * std::f32::consts::PI * 330.0 * i as f32 / rate as f32).sin();
            out.extend(std::iter::repeat_n(v, channels));
        }
        out
    }

    #[test]
    fn gain_falls_with_distance_to_nothing_at_the_range() {
        assert_eq!(proximity_gain(0.0, 10.0), 1.0);
        assert!(proximity_gain(2.0, 10.0) > 0.9);
        assert!(proximity_gain(5.0, 10.0) > proximity_gain(8.0, 10.0));
        assert_eq!(proximity_gain(10.0, 10.0), 0.0);
        assert_eq!(proximity_gain(50.0, 10.0), 0.0);
        assert_eq!(proximity_gain(1.0, 0.0), 0.0);
        assert_eq!(proximity_gain(f32::NAN, 10.0), 0.0);
        assert_eq!(distance([0.0, 0.0, 0.0], [3.0, 4.0, 0.0]), 5.0);
    }

    #[test]
    fn nothing_is_sent_unless_transmitting() {
        let mut c = Capture::new(44_100, 2);
        let block = tone_block(44_100, 2, 0, 4410);
        assert!(c.push(&block, Transmit::Off).is_empty());
        assert!(!c.sending());
        let frames = c.push(&block, Transmit::On);
        // 100 ms of sound: five frames (the first block's were dropped).
        assert!((4..=6).contains(&frames.len()), "{}", frames.len());
        assert!(c.sending());
        let seqs: Vec<u32> = frames.iter().map(|f| f.seq).collect();
        assert_eq!(seqs, (1..=frames.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn open_mic_sends_speech_not_silence() {
        let mut c = Capture::new(48_000, 1);
        let quiet = vec![0.0005f32; 48_000];
        assert!(c.push(&quiet, Transmit::Gated).is_empty());
        let loud = tone_block(48_000, 1, 0, 4800);
        // 100 ms of tone: four or five frames (one straddles the start).
        let sent = c.push(&loud, Transmit::Gated).len();
        assert!((4..=5).contains(&sent), "{sent}");
        // The gate holds 300 ms after the last loud frame, then closes.
        let after = c.push(&quiet, Transmit::Gated).len();
        assert!((15..=16).contains(&after), "{after}");
        assert!(c.push(&quiet, Transmit::Gated).is_empty());
    }

    /// Microphone to speakers through everything but the network and the
    /// devices: capture at 44.1 kHz stereo, frames delivered out of order
    /// and one lost, mixed at a distance, played at 48 kHz. The tone comes
    /// out, quieter for the distance, and never past full scale.
    #[test]
    fn loopback_from_capture_to_playback() {
        let mut c = Capture::new(44_100, 2);
        let mut frames = Vec::new();
        for b in 0..20 {
            frames.extend(c.push(&tone_block(44_100, 2, b * 2205, 2205), Transmit::On));
        }
        assert!(frames.len() >= 18, "{}", frames.len());
        let mut m = Mixer::new();
        let me = 7;
        // Swap pairs and lose one.
        let mut order: Vec<usize> = (0..frames.len()).collect();
        for p in order.chunks_mut(2) {
            p.reverse();
        }
        order.retain(|&i| i != 9);
        let mut near = Vec::new();
        let mut now = 0;
        for (n, &i) in order.iter().enumerate() {
            m.received(me, frames[i].clone(), now);
            if n >= 2 {
                now += 20;
                if let Some(f) = m.mix(now, |_| 1.0) {
                    near.extend_from_slice(&f);
                }
            }
        }
        assert!(m.talking(me, now));
        assert_eq!(m.talkers(now), vec![me]);
        assert!(!m.talking(me, now + TALKING_HOLD_MS + 1));
        let level = rms(&near[FRAME * 4..]);
        assert!(level > 0.1, "the tone is heard: {level}");
        assert!(near.iter().all(|v| v.abs() <= 1.0));

        // The same at 80 % of the range: much quieter.
        let mut c2 = Capture::new(48_000, 1);
        let mut m2 = Mixer::new();
        let mut far = Vec::new();
        let g = proximity_gain(8.0, 10.0);
        for b in 0..20 {
            for f in c2.push(&tone_block(48_000, 1, b * 960, 960), Transmit::On) {
                m2.received(1, f, b as u64 * 20);
            }
            if let Some(f) = m2.mix(b as u64 * 20, |_| g) {
                far.extend_from_slice(&f);
            }
        }
        let far_level = rms(&far[FRAME * 4..]);
        assert!(
            far_level < level * 0.3 && far_level > 0.0,
            "{far_level} vs {level}"
        );
    }

    #[test]
    fn mixing_two_talkers_stays_in_range_and_silence_is_none() {
        let mut m = Mixer::new();
        assert!(m.mix(0, |_| 1.0).is_none());
        let mut caps = [Capture::new(48_000, 1), Capture::new(48_000, 1)];
        for b in 0..10 {
            for (who, c) in caps.iter_mut().enumerate() {
                let loud: Vec<f32> = tone_block(48_000, 1, b * 960, 960)
                    .iter()
                    .map(|v| v * 3.0)
                    .collect();
                for f in c.push(&loud, Transmit::On) {
                    m.received(who as PlayerId + 1, f, 0);
                }
            }
        }
        let mut peak = 0.0f32;
        while let Some(f) = m.mix(0, |_| 2.0) {
            peak = f.iter().fold(peak, |p, v| p.max(v.abs()));
        }
        assert!(peak <= 1.0 && peak > 0.5, "{peak}");
        assert!(m.mix(FORGET_MS + 1, |_| 1.0).is_none());
        assert!(m.talkers(FORGET_MS + 1).is_empty());
    }

    #[test]
    fn invalid_frames_are_ignored() {
        let mut m = Mixer::new();
        m.received(
            1,
            VoiceFrame {
                seq: 1,
                data: vec![],
            },
            0,
        );
        assert!(!m.talking(1, 0));
    }
}
