//! Opus at 48 kHz mono in 20 ms frames, the one format voice uses on the
//! wire.

use crate::{FRAME, RATE};

/// Speech bitrate: clear voice for a game at ~60 bytes a frame.
const BITRATE: i32 = 24_000;
/// Largest packet the encoder may write (the wire allows a little more).
const PACKET_MAX: usize = 400;

pub struct Encoder(opus_rs::OpusEncoder);

impl Encoder {
    pub fn new() -> Self {
        let mut e = opus_rs::OpusEncoder::new(RATE as i32, 1, opus_rs::Application::Voip)
            .expect("48 kHz mono is a valid Opus configuration");
        e.bitrate_bps = BITRATE;
        Self(e)
    }

    /// One frame of samples in `-1.0..=1.0` to an Opus packet; `None` if the
    /// encoder refused it (it does not for well-formed frames).
    pub fn encode(&mut self, pcm: &[f32; FRAME]) -> Option<Vec<u8>> {
        let mut out = vec![0u8; PACKET_MAX];
        let n = self.0.encode(pcm, FRAME, &mut out).ok()?;
        (n > 0).then(|| {
            out.truncate(n);
            out
        })
    }
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Decoder(opus_rs::OpusDecoder);

impl Decoder {
    pub fn new() -> Self {
        Self(opus_rs::OpusDecoder::new(RATE as i32, 1).expect("48 kHz mono is valid"))
    }

    /// A packet to one frame. A packet the decoder cannot read (garbage
    /// from a broken peer) is concealed like a lost one.
    pub fn decode(&mut self, packet: &[u8], out: &mut [f32; FRAME]) {
        match self.0.decode(packet, FRAME, out) {
            Ok(n) if n == FRAME => {}
            _ => self.conceal(out),
        }
    }

    /// A frame for one that never came, continuing the last sound.
    pub fn conceal(&mut self, out: &mut [f32; FRAME]) {
        if !matches!(self.0.decode(&[], FRAME, out), Ok(n) if n == FRAME) {
            out.fill(0.0);
        }
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, amp: f32, start: usize) -> [f32; FRAME] {
        std::array::from_fn(|i| {
            let t = (start + i) as f32 / RATE as f32;
            amp * (2.0 * std::f32::consts::PI * freq * t).sin()
        })
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// The decoded signal, aligned to the input by the codec's delay, is
    /// the tone that went in: similar level, and it correlates.
    #[test]
    fn a_tone_survives_the_round_trip() {
        let mut enc = Encoder::new();
        let mut dec = Decoder::new();
        let mut input = Vec::new();
        let mut output = Vec::new();
        let mut sizes = Vec::new();
        for f in 0..50 {
            let pcm = tone(440.0, 0.3, f * FRAME);
            let packet = enc.encode(&pcm).expect("encodes");
            assert!(packet.len() <= am_protocol::limits::VOICE_FRAME_MAX);
            sizes.push(packet.len());
            let mut out = [0.0; FRAME];
            dec.decode(&packet, &mut out);
            input.extend_from_slice(&pcm);
            output.extend_from_slice(&out);
        }
        let avg = sizes.iter().sum::<usize>() / sizes.len();
        assert!((20..=120).contains(&avg), "about 24 kb/s: {avg} bytes");
        // Skip the start (encoder warm-up), find the delay, compare.
        let a = &input[FRAME * 10..FRAME * 40];
        let best = (0..1000)
            .map(|d| {
                let b = &output[FRAME * 10 + d..FRAME * 40 + d];
                let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
                (dot / (rms(a) * rms(b) * a.len() as f32), d)
            })
            .fold((f32::MIN, 0), |m, c| if c.0 > m.0 { c } else { m });
        assert!(best.0 > 0.9, "correlation {} at delay {}", best.0, best.1);
        let level = rms(&output[FRAME * 10..FRAME * 40]) / rms(a);
        assert!((0.7..1.3).contains(&level), "level ratio {level}");
    }

    #[test]
    fn lost_and_broken_packets_are_concealed_not_errors() {
        let mut enc = Encoder::new();
        let mut dec = Decoder::new();
        let mut out = [0.0; FRAME];
        for f in 0..10 {
            let p = enc.encode(&tone(300.0, 0.3, f * FRAME)).unwrap();
            dec.decode(&p, &mut out);
        }
        dec.conceal(&mut out);
        assert!(out.iter().all(|v| v.is_finite()));
        assert!(rms(&out) > 0.01, "concealment continues the sound");
        dec.decode(&[0xff, 0x00, 0x13, 0x37], &mut out);
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 2.0));
    }
}
