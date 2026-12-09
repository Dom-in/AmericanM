//! Smooths one talker's frames: datagrams arrive late, early, twice, out of
//! order or not at all, and playback needs one frame every 20 ms.
//!
//! The buffer waits until [`TARGET`] frames are in before it starts
//! playing a talk spurt, then hands out frames in sequence order, one per
//! call. A missing frame is reported as lost (the decoder conceals it) and
//! skipped; a frame that comes after its turn is dropped. When the talker
//! stops, a few lost frames let the sound fade, then the buffer goes idle
//! and buffers again for the next spurt.

use std::collections::BTreeMap;

/// Frames buffered before a spurt starts playing: 60 ms of delay to absorb
/// network jitter.
pub const TARGET: usize = 3;
/// Most frames held; past this the oldest go (the talker's clock runs
/// faster than ours, or a burst arrived at once).
pub const MAX: usize = 25;
/// Lost frames in a row, with nothing buffered, before the spurt is over.
pub const END_AFTER: u32 = 5;
/// A sequence number this far behind the last one played is a restarted
/// sender (a new session), not a late frame.
const RESTART_GAP: u32 = 3000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pop {
    /// The next frame.
    Frame(Vec<u8>),
    /// The next frame is missing: conceal it.
    Lost,
    /// Nothing to play (idle, or buffering the start of a spurt).
    Silent,
}

#[derive(Debug, Default)]
pub struct JitterBuffer {
    frames: BTreeMap<u32, Vec<u8>>,
    /// The sequence number due next, while a spurt plays.
    next: Option<u32>,
    /// Frames before this one were played or given up on.
    floor: u32,
    /// Lost frames in a row with an empty buffer.
    starved: u32,
}

impl JitterBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, seq: u32, data: Vec<u8>) {
        if seq < self.floor {
            if self.floor - seq < RESTART_GAP {
                return; // late or a duplicate
            }
            *self = Self::default();
        }
        self.frames.insert(seq, data);
        while self.frames.len() > MAX {
            if let Some((s, _)) = self.frames.pop_first() {
                self.floor = s + 1;
                if self.next.is_some_and(|n| n <= s) {
                    self.next = Some(s + 1);
                }
            }
        }
    }

    /// Frames waiting.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Whether a spurt is playing.
    pub fn playing(&self) -> bool {
        self.next.is_some()
    }

    /// What to play for the next 20 ms.
    pub fn pop(&mut self) -> Pop {
        let next = match self.next {
            Some(n) => n,
            None if self.frames.len() >= TARGET => {
                let first = *self.frames.keys().next().expect("not empty");
                self.starved = 0;
                first
            }
            None => return Pop::Silent,
        };
        self.floor = next + 1;
        if let Some(data) = self.frames.remove(&next) {
            self.next = Some(next + 1);
            self.starved = 0;
            return Pop::Frame(data);
        }
        if self.frames.is_empty() {
            self.starved += 1;
            if self.starved > END_AFTER {
                self.next = None;
                self.starved = 0;
                return Pop::Silent;
            }
        }
        self.next = Some(next + 1);
        Pop::Lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: u8) -> Vec<u8> {
        vec![n]
    }

    fn frame(p: Pop) -> Option<u8> {
        match p {
            Pop::Frame(d) => Some(d[0]),
            _ => None,
        }
    }

    #[test]
    fn waits_for_the_target_then_plays_in_order() {
        let mut j = JitterBuffer::new();
        j.insert(11, f(11));
        j.insert(10, f(10));
        assert_eq!(j.pop(), Pop::Silent, "buffering");
        j.insert(12, f(12));
        assert_eq!(frame(j.pop()), Some(10));
        assert_eq!(frame(j.pop()), Some(11));
        j.insert(14, f(14));
        assert_eq!(frame(j.pop()), Some(12));
        assert_eq!(j.pop(), Pop::Lost, "13 never came");
        assert_eq!(frame(j.pop()), Some(14));
        // 13 shows up after its turn: dropped.
        j.insert(13, f(13));
        assert!(j.is_empty());
    }

    #[test]
    fn duplicates_play_once() {
        let mut j = JitterBuffer::new();
        for s in [1, 1, 2, 3, 2] {
            j.insert(s, f(s as u8));
        }
        let played: Vec<_> = (0..3).filter_map(|_| frame(j.pop())).collect();
        assert_eq!(played, vec![1, 2, 3]);
        j.insert(2, f(2));
        assert_eq!(j.pop(), Pop::Lost);
    }

    #[test]
    fn a_spurt_fades_out_then_the_next_buffers_again() {
        let mut j = JitterBuffer::new();
        for s in 1..=3 {
            j.insert(s, f(s as u8));
        }
        for _ in 0..3 {
            assert!(frame(j.pop()).is_some());
        }
        for _ in 0..END_AFTER {
            assert_eq!(j.pop(), Pop::Lost, "the decoder fades the sound");
        }
        assert_eq!(j.pop(), Pop::Silent);
        assert!(!j.playing());
        // The next spurt (the sender's numbers kept counting).
        j.insert(100, f(100));
        assert_eq!(j.pop(), Pop::Silent);
        j.insert(101, f(101));
        j.insert(102, f(102));
        assert_eq!(frame(j.pop()), Some(100));
    }

    #[test]
    fn a_burst_beyond_the_maximum_drops_the_oldest() {
        let mut j = JitterBuffer::new();
        for s in 1..=(MAX as u32 + 10) {
            j.insert(s, f(s as u8));
        }
        assert_eq!(j.len(), MAX);
        assert_eq!(frame(j.pop()), Some(11));
        j.insert(5, f(5));
        assert_eq!(j.len(), MAX - 1, "older than what was dropped: late");
    }

    #[test]
    fn a_restarted_sender_starts_over() {
        let mut j = JitterBuffer::new();
        for s in 10_000..10_003 {
            j.insert(s, f(1));
        }
        for _ in 0..3 {
            j.pop();
        }
        for s in 1..=3 {
            j.insert(s, f(s as u8));
        }
        assert_eq!(frame(j.pop()), Some(1));
    }

    #[test]
    fn steady_jitter_plays_every_frame() {
        // Frames come in pairs swapped and some late by two slots; with the
        // 60 ms buffer every frame still plays, in order.
        let mut j = JitterBuffer::new();
        let arrivals = [2, 1, 3, 5, 4, 6, 8, 7, 9, 10, 12, 11, 13, 14, 15];
        let mut played = Vec::new();
        for (i, s) in arrivals.iter().enumerate() {
            j.insert(*s, f(*s as u8));
            if i >= 2 {
                played.extend(frame(j.pop()));
            }
        }
        while let Some(x) = frame(j.pop()) {
            played.push(x);
        }
        assert_eq!(played, (1..=15).collect::<Vec<u8>>());
    }
}
