//! Adaptive playout with a bounded reorder window for 2.5?120ms Opus packets.
use std::time::Instant;

const SLOTS: usize = 8;
const MIN_DELAY_TICKS: u8 = 2;
const MAX_DELAY_TICKS: u8 = 5;
const TICK_US: i64 = 20_000;

struct Arrival {
	sequence: u16,
	timestamp: u32,
	at: Instant,
	seen: u64,
}

#[derive(Default)]
pub(crate) struct Jitter {
	packets: Vec<(u16, Vec<u8>)>,
	next: Option<u16>,
	delay_ticks: u8,
	started: bool,
	missing: u8,
	last_arrival: Option<Arrival>,
	jitter_us: i64,
}
impl Jitter {
	pub fn clear(&mut self) {
		*self = Self::default();
	}
	fn target_ticks(&self) -> u8 {
		// Allow four times the smoothed spacing error, in whole playout ticks.
		(MIN_DELAY_TICKS + (self.jitter_us * 4 / TICK_US) as u8).min(MAX_DELAY_TICKS)
	}

	fn observe_arrival(&mut self, sequence: u16, timestamp: u32, arrival: Instant) {
		let Some(last) = &mut self.last_arrival else {
			self.last_arrival = Some(Arrival {
				sequence,
				timestamp,
				at: arrival,
				seen: 1,
			});
			return;
		};
		let elapsed = arrival.saturating_duration_since(last.at).as_micros();
		if self.next.is_none() && elapsed >= 1_000_000 {
			*last = Arrival {
				sequence,
				timestamp,
				at: arrival,
				seen: 1,
			};
			return;
		}
		let distance = sequence.wrapping_sub(last.sequence) as i16;
		let samples = timestamp.wrapping_sub(last.timestamp) as i32;
		if distance > 0 {
			let seen = last.seen.checked_shl(distance as u32).unwrap_or(0) | 1;
			*last = Arrival {
				sequence,
				timestamp,
				at: arrival,
				seen,
			};
		} else {
			// A reordered packet can expose lateness the newest packet missed.
			// Count it once and keep the newest packet as the timing reference.
			let Some(bit) = 1_u64.checked_shl(u32::from(distance.unsigned_abs())) else {
				return;
			};
			if last.seen & bit != 0 {
				return;
			}
			last.seen |= bit;
		}
		// Skip timing discontinuities. RTP time already accounts for skipped sequences.
		if elapsed < 1_000_000 && samples != 0 && samples.unsigned_abs() <= 48_000 {
			let media_us = i64::from(samples) * 1_000_000 / 48_000;
			let error = (elapsed as i64 - media_us).abs().min(60_000);
			self.jitter_us += (error - self.jitter_us) / 8;
		}
	}

	pub fn push(&mut self, sequence: u16, timestamp: u32, arrival: Instant, opus: Vec<u8>) {
		if opus.len() > 1275 {
			return;
		}
		self.observe_arrival(sequence, timestamp, arrival);
		if self.next.is_none() {
			self.next = Some(sequence);
		}
		let distance = sequence.wrapping_sub(self.next.unwrap());
		if distance >= 32768 {
			return;
		}
		if distance >= SLOTS as u16 {
			self.packets.clear();
			self.next = Some(sequence);
			self.delay_ticks = 0;
			self.started = false;
			self.missing = 0;
		}
		if self.packets.len() < SLOTS && !self.packets.iter().any(|(id, _)| *id == sequence) {
			self.packets.push((sequence, opus));
		}
	}
	/// An empty packet requests Opus packet-loss concealment, at most three consecutive packets.
	pub fn pop(&mut self) -> Option<Vec<u8>> {
		let next = self.next?;
		let target = self.target_ticks();
		if !self.started {
			// Short packets can fill the bounded window before the target. Start before
			// the next arrival would repeatedly reset a full window.
			if self.delay_ticks < target && self.packets.len() < SLOTS {
				self.delay_ticks += 1;
				return None;
			}
			self.started = true;
		}
		if let Some(index) = self.packets.iter().position(|(id, _)| *id == next) {
			self.next = Some(next.wrapping_add(1));
			self.missing = 0;
			return Some(self.packets.swap_remove(index).1);
		}
		if self.missing == 0 && self.delay_ticks < target {
			// Grow at an underrun, when waiting one tick may still save the packet.
			// Apply a smaller target on the next talkspurt to avoid dropping speech.
			self.delay_ticks += 1;
			return None;
		}
		self.next = Some(next.wrapping_add(1));
		self.missing += 1;
		if self.missing > 3 {
			// Stop concealing the gap, but retain speech that already arrived after it.
			if let Some((index, (sequence, _))) = self
				.packets
				.iter()
				.enumerate()
				.min_by_key(|(_, (sequence, _))| sequence.wrapping_sub(next))
			{
				self.next = Some(sequence.wrapping_add(1));
				self.missing = 0;
				return Some(self.packets.swap_remove(index).1);
			}
			self.next = None;
			self.delay_ticks = 0;
			self.started = false;
			self.missing = 0;
			return None;
		}
		Some(Vec::new())
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;

	fn push(jitter: &mut Jitter, sequence: u16, opus: Vec<u8>) {
		jitter.push(sequence, 0, Instant::now(), opus);
	}

	#[test]
	fn bursty_delivery_preserves_late_packets_and_reduces_delay_after_silence() {
		let mut jitter = Jitter::default();
		let start = Instant::now();
		let sequence = |index: u8| (u16::MAX - 3).wrapping_add(u16::from(index));
		let timestamp = |index: u8| (u32::MAX - 2880).wrapping_add(u32::from(index) * 960);
		let mut arrivals: Vec<_> = (0_u8..80)
			.filter(|&index| index != 35)
			.map(|index| {
				let delay = if index < 48 {
					[0, 32, 0, 30, 2, 53, 0, 35][usize::from(index % 8)]
				} else {
					0
				};
				(u64::from(index) * 20 + delay, index)
			})
			.collect();
		arrivals.sort_unstable();
		let mut arrivals = arrivals.into_iter().peekable();
		let mut played = Vec::new();
		let mut concealed = 0;
		for tick in (0..=1700).step_by(20) {
			while arrivals.peek().is_some_and(|(at, _)| *at <= tick) {
				let (at, index) = arrivals.next().unwrap();
				jitter.push(
					sequence(index),
					timestamp(index),
					start + Duration::from_millis(at),
					vec![index],
				);
			}
			assert!(jitter.packets.len() <= SLOTS);
			if let Some(packet) = jitter.pop() {
				if let [index] = packet[..] {
					assert!(tick - u64::from(index) * 20 <= 100);
					played.push(index);
					if index == 79 {
						break;
					}
				} else {
					concealed += 1;
				}
			}
		}
		assert!(
			played
				.into_iter()
				.eq((0_u8..80).filter(|&index| index != 35))
		);
		assert_eq!(concealed, 1);
		for _ in 0..3 {
			assert_eq!(jitter.pop(), Some(vec![]));
		}
		assert!(jitter.pop().is_none());
		jitter.push(
			sequence(80),
			timestamp(80),
			start + Duration::from_secs(3),
			vec![80],
		);
		assert!(jitter.pop().is_none());
		assert!(jitter.pop().is_none());
		assert_eq!(jitter.pop(), Some(vec![80]));
	}

	#[test]
	fn burst_loss_preserves_buffered_recovery_and_resets_on_far_jump() {
		for first in [0u16, u16::MAX - 2] {
			let mut jitter = Jitter::default();
			push(&mut jitter, first, vec![0]);
			for offset in [7, 5, 6] {
				push(&mut jitter, first.wrapping_add(offset), vec![offset as u8]);
			}
			assert!(jitter.pop().is_none());
			assert!(jitter.pop().is_none());
			assert_eq!(jitter.pop(), Some(vec![0]));
			for _ in 0..3 {
				assert_eq!(jitter.pop(), Some(vec![]));
			}
			for offset in [5, 6, 7] {
				assert_eq!(jitter.pop(), Some(vec![offset]));
			}
			for _ in 0..2 {
				assert_eq!(jitter.pop(), Some(vec![]));
			}
			push(&mut jitter, first.wrapping_add(100), vec![100]);
			assert_eq!(jitter.missing, 0);
			assert!(jitter.pop().is_none());
			assert!(jitter.pop().is_none());
			assert_eq!(jitter.pop(), Some(vec![100]));
		}
	}
	#[test]
	fn bounded_reordering_loss_duplicates_and_wrap() {
		let mut jitter = Jitter::default();
		push(&mut jitter, u16::MAX, vec![1]);
		push(&mut jitter, 1, vec![3]);
		push(&mut jitter, 0, vec![2]);
		push(&mut jitter, 0, vec![9]);
		assert!(jitter.pop().is_none());
		assert!(jitter.pop().is_none());
		assert_eq!(jitter.pop(), Some(vec![1]));
		assert_eq!(jitter.pop(), Some(vec![2]));
		assert_eq!(jitter.pop(), Some(vec![3]));
		for _ in 0..3 {
			assert_eq!(jitter.pop(), Some(vec![]));
		}
		assert!(jitter.pop().is_none());
		assert!(jitter.pop().is_none());
		for sequence in 0..1000 {
			push(&mut jitter, sequence, vec![1; 1275]);
			assert!(jitter.packets.len() <= SLOTS);
		}
		push(&mut jitter, 1000, vec![0; 1276]);
		assert!(jitter.packets.len() <= SLOTS);
	}
}
