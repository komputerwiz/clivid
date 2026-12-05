//! Median-cut palette generation and nearest-color lookup.

use crate::Rgb;
use std::borrow::Cow;
use std::collections::HashMap;

/// Build a palette of at most `n` colors from `pixels` (which is reordered).
pub fn median_cut(pixels: &mut [[u8; 3]], n: usize) -> Vec<Rgb> {
	if pixels.is_empty() {
		return vec![Rgb::default()];
	}

	// Each box is a half-open range into `pixels`.
	let mut boxes: Vec<(usize, usize)> = vec![(0, pixels.len())];
	while boxes.len() < n.max(1) {
		let mut best: Option<(usize, usize, u64)> = None; // (box index, channel, score)
		for (i, &(s, e)) in boxes.iter().enumerate() {
			if e - s < 2 {
				continue;
			}
			let (channel, range) = widest_channel(&pixels[s..e]);
			if range == 0 {
				continue;
			}
			let score = range as u64 * (e - s) as u64;
			if best.is_none_or(|(_, _, b)| score > b) {
				best = Some((i, channel, score));
			}
		}
		let Some((i, channel, _)) = best else { break };

		let (s, e) = boxes[i];
		pixels[s..e].sort_unstable_by_key(|p| p[channel]);
		let mid = s + (e - s) / 2;
		boxes[i] = (s, mid);
		boxes.push((mid, e));
	}

	boxes
		.iter()
		.map(|&(s, e)| {
			let count = (e - s) as u64;
			let mut sum = [0u64; 3];
			for p in &pixels[s..e] {
				for c in 0..3 {
					sum[c] += p[c] as u64;
				}
			}
			Rgb::new(((sum[0] + count / 2) / count) as u8, ((sum[1] + count / 2) / count) as u8, ((sum[2] + count / 2) / count) as u8)
		})
		.collect()
}

fn widest_channel(pixels: &[[u8; 3]]) -> (usize, u8) {
	let mut min = [255u8; 3];
	let mut max = [0u8; 3];
	for p in pixels {
		for c in 0..3 {
			min[c] = min[c].min(p[c]);
			max[c] = max[c].max(p[c]);
		}
	}
	(0..3).map(|c| (c, max[c] - min[c])).max_by_key(|&(_, range)| range).unwrap()
}

/// Most colors remembered by a `Quantizer` (about 8 MB); results are the same either way.
const MAX_CACHED: usize = 1 << 18;

/// Maps colors to their nearest palette entry, caching results.
pub struct Quantizer<'a> {
	palette: Cow<'a, [Rgb]>,
	cache: HashMap<[u8; 3], u8>,
}

impl<'a> Quantizer<'a> {
	/// Borrows a slice or takes a `Vec`, so a quantizer can live inside a longer-lived value.
	pub fn new(palette: impl Into<Cow<'a, [Rgb]>>) -> Self {
		Self { palette: palette.into(), cache: HashMap::new() }
	}

	pub fn index(&mut self, color: [u8; 3]) -> u8 {
		if let Some(&i) = self.cache.get(&color) {
			return i;
		}
		// Averaged cell colors on long videos are nearly all distinct; don't keep them all.
		if self.cache.len() >= MAX_CACHED {
			self.cache.clear();
		}
		let i = self.palette.iter().enumerate().min_by_key(|(_, p)| distance(**p, color)).map(|(i, _)| i as u8).unwrap_or(0);
		self.cache.insert(color, i);
		i
	}
}

fn distance(p: Rgb, c: [u8; 3]) -> i32 {
	let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
	d(p.r, c[0]) + d(p.g, c[1]) + d(p.b, c[2])
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn few_colors_are_preserved() {
		let mut px = vec![[255, 0, 0]; 10];
		px.extend(vec![[0, 0, 255]; 10]);
		let pal = median_cut(&mut px, 16);
		assert!(pal.contains(&Rgb::new(255, 0, 0)));
		assert!(pal.contains(&Rgb::new(0, 0, 255)));
		assert_eq!(pal.len(), 2);
	}

	#[test]
	fn quantizer_stays_correct_when_its_cache_overflows() {
		let pal = [Rgb::new(0, 0, 0), Rgb::new(255, 255, 255)];
		let mut q = Quantizer::new(&pal);
		for n in 0..(MAX_CACHED as u32 * 2 + 10) {
			let c = [(n >> 8) as u8, n as u8, (n >> 16) as u8];
			let expected = if c.iter().map(|&v| v as u32).sum::<u32>() > 382 { 1 } else { 0 };
			assert_eq!(q.index(c), expected);
		}
		assert!(q.cache.len() <= MAX_CACHED);
	}

	#[test]
	fn quantizer_picks_nearest() {
		let pal = [Rgb::new(0, 0, 0), Rgb::new(255, 255, 255)];
		let mut q = Quantizer::new(&pal);
		assert_eq!(q.index([10, 10, 10]), 0);
		assert_eq!(q.index([250, 240, 255]), 1);
	}
}
