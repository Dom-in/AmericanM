//! Sound devices run at their own rate and channel count (often 44.1 or
//! 48 kHz stereo); voice is 48 kHz mono. Linear interpolation is enough for
//! speech.

/// Streaming linear resampler, mono.
#[derive(Debug, Clone)]
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Where the next output sample is, in input samples, relative to the
    /// start of the next input block (-1 is the last sample of the block
    /// before).
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        Self {
            step: f64::from(from_rate.max(1)) / f64::from(to_rate.max(1)),
            pos: 0.0,
            last: 0.0,
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let n = input.len();
        if n == 0 {
            return;
        }
        let at = |i: isize| -> f32 { if i < 0 { self.last } else { input[i as usize] } };
        while self.pos < (n - 1) as f64 {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let i = i as isize;
            out.push(at(i) * (1.0 - frac) + at(i + 1) * frac);
            self.pos += self.step;
        }
        self.pos -= n as f64;
        self.last = input[n - 1];
    }
}

/// Interleaved device samples to mono (the channels' average).
pub fn downmix(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    let channels = channels.max(1);
    out.extend(
        interleaved
            .chunks_exact(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32),
    );
}

/// Mono to interleaved device samples (the same on every channel).
pub fn upmix(mono: &[f32], channels: usize, out: &mut Vec<f32>) {
    for &s in mono {
        out.extend(std::iter::repeat_n(s, channels.max(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_rate_passes_through_one_sample_late() {
        let mut r = Resampler::new(48_000, 48_000);
        let mut out = Vec::new();
        r.process(&[1.0, 2.0, 3.0], &mut out);
        r.process(&[4.0, 5.0], &mut out);
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn rates_convert_with_the_right_count_in_small_blocks() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000)] {
            let mut r = Resampler::new(from, to);
            let mut out = Vec::new();
            let input: Vec<f32> = (0..from).map(|i| (i as f32 * 0.01).sin()).collect();
            for block in input.chunks(441) {
                r.process(block, &mut out);
            }
            let want = to as i64;
            assert!(
                (out.len() as i64 - want).abs() <= 2,
                "{from}->{to}: {} samples",
                out.len()
            );
            // A smooth signal stays smooth: no jumps at block edges.
            let max_step = out
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max);
            assert!(max_step < 0.02, "{from}->{to}: step {max_step}");
        }
    }

    #[test]
    fn channels_mix_down_and_up() {
        let mut mono = Vec::new();
        downmix(&[1.0, 0.0, 0.5, 0.5, 1.0], 2, &mut mono);
        assert_eq!(mono, vec![0.5, 0.5]);
        let mut st = Vec::new();
        upmix(&[0.25, -1.0], 2, &mut st);
        assert_eq!(st, vec![0.25, 0.25, -1.0, -1.0]);
    }
}
