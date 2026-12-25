//! Error-diffusion dithering with the common kernels.
//!
//! - Error is never carried across a row edge; weights that fall off the right side are dropped.
//! - Jarvis-Judice-Ninke uses the standard last row `1 3 5 3 1`, so its weights sum to 48/48.
//! - Fan uses its published second row `1 3 5 0` (5/16 straight below the pixel).

use std::str::FromStr;

/// The error-diffusion kernel used to choose braille dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dither {
	/// Plain threshold, no error diffusion.
	None,
	/// Floyd-Steinberg.
	FloydSteinberg,
	/// Stucki.
	Stucki,
	/// Atkinson.
	Atkinson,
	/// Jarvis-Judice-Ninke.
	JarvisJudiceNinke,
	/// Burkes.
	Burkes,
	/// Sierra (the three-row kernel).
	SierraFull,
	/// Two-row Sierra.
	Sierra2,
	/// Sierra Lite.
	SierraLite,
	/// Fan.
	Fan,
}

struct Kernel {
	/// Column of the current pixel within the first row of `rows`.
	origin_x: usize,
	/// Weights by row and column; the first row is the current pixel's row.
	rows: &'static [&'static [u32]],
	denominator: u32,
}

impl Dither {
	/// Every kernel.
	pub const ALL: [Dither; 10] = [
		Dither::None,
		Dither::FloydSteinberg,
		Dither::Stucki,
		Dither::Atkinson,
		Dither::JarvisJudiceNinke,
		Dither::Burkes,
		Dither::SierraFull,
		Dither::Sierra2,
		Dither::SierraLite,
		Dither::Fan,
	];

	/// The name used on the command line.
	pub fn name(self) -> &'static str {
		match self {
			Dither::None => "none",
			Dither::FloydSteinberg => "floyd-steinberg",
			Dither::Stucki => "stucki",
			Dither::Atkinson => "atkinson",
			Dither::JarvisJudiceNinke => "jjn",
			Dither::Burkes => "burkes",
			Dither::SierraFull => "sierra",
			Dither::Sierra2 => "sierra-2",
			Dither::SierraLite => "sierra-lite",
			Dither::Fan => "fan",
		}
	}

	fn kernel(self) -> Option<Kernel> {
		let (origin_x, rows, denominator): (usize, &'static [&'static [u32]], u32) = match self {
			Dither::None => return None,
			Dither::FloydSteinberg => (1, &[&[0, 0, 7], &[3, 5, 1]], 16),
			Dither::Stucki => (2, &[&[0, 0, 0, 8, 4], &[2, 4, 8, 4, 2], &[1, 2, 4, 2, 1]], 42),
			Dither::Atkinson => (1, &[&[0, 0, 1, 1], &[1, 1, 1, 0], &[0, 1, 0, 0]], 8),
			Dither::JarvisJudiceNinke => (2, &[&[0, 0, 0, 7, 5], &[3, 5, 7, 5, 3], &[1, 3, 5, 3, 1]], 48),
			Dither::Burkes => (2, &[&[0, 0, 0, 8, 4], &[2, 4, 8, 4, 2]], 32),
			Dither::SierraFull => (2, &[&[0, 0, 0, 5, 3], &[2, 4, 5, 4, 2], &[0, 2, 3, 2, 0]], 32),
			Dither::Sierra2 => (2, &[&[0, 0, 0, 4, 3], &[1, 2, 3, 2, 1]], 16),
			Dither::SierraLite => (2, &[&[0, 0, 0, 2], &[1, 1, 0, 0]], 4),
			Dither::Fan => (2, &[&[0, 0, 0, 7], &[1, 3, 5, 0]], 16),
		};
		Some(Kernel { origin_x, rows, denominator })
	}
}

impl FromStr for Dither {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, String> {
		Dither::ALL.into_iter().find(|d| d.name() == s).ok_or_else(|| {
			let names: Vec<_> = Dither::ALL.iter().map(|d| d.name()).collect();
			format!("unknown dither '{s}' (expected one of: {})", names.join(", "))
		})
	}
}

/// Reduce a luma plane (0..=255, row-major) to on/off pixels: `true` where the
/// value is above `threshold`. The plane is modified as error is diffused.
pub fn dither(luma: &mut [f32], width: usize, height: usize, threshold: f32, method: Dither) -> Vec<bool> {
	assert_eq!(luma.len(), width * height);
	let kernel = method.kernel();
	let mut out = vec![false; luma.len()];

	for y in 0..height {
		for x in 0..width {
			let i = y * width + x;
			let value = luma[i];
			let on = value > threshold;
			out[i] = on;

			let Some(k) = &kernel else { continue };
			let error = value - if on { 255.0 } else { 0.0 };
			for (dy, row) in k.rows.iter().enumerate() {
				let ny = y + dy;
				if ny >= height {
					break;
				}
				for (kx, &weight) in row.iter().enumerate() {
					if weight == 0 {
						continue;
					}
					let Some(nx) = (x + kx).checked_sub(k.origin_x) else { continue };
					if nx >= width {
						continue;
					}
					luma[ny * width + nx] += error * weight as f32 / k.denominator as f32;
				}
			}
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn kernel_weights_sum_to_one_except_atkinson() {
		for d in Dither::ALL {
			let Some(k) = d.kernel() else { continue };
			let sum: u32 = k.rows.iter().flat_map(|r| r.iter()).sum();
			if d == Dither::Atkinson {
				assert_eq!(sum, 6, "Atkinson deliberately discards 1/4 of the error");
				assert_eq!(k.denominator, 8);
			} else {
				assert_eq!(sum, k.denominator, "{d:?}");
			}
		}
	}

	#[test]
	fn names_round_trip() {
		for d in Dither::ALL {
			assert_eq!(d.name().parse::<Dither>(), Ok(d));
		}
		assert!("bogus".parse::<Dither>().is_err());
	}

	#[test]
	fn threshold_only_is_exact() {
		let mut luma = vec![10.0, 200.0, 127.0, 128.0];
		assert_eq!(dither(&mut luma, 4, 1, 127.0, Dither::None), [false, true, false, true]);
	}

	#[test]
	fn diffusion_preserves_average_brightness() {
		for d in Dither::ALL.into_iter().filter(|d| !matches!(d, Dither::None | Dither::Atkinson)) {
			let (w, h) = (64, 64);
			let mut luma = vec![255.0 * 0.3; w * h];
			let lit = dither(&mut luma, w, h, 127.0, d).into_iter().filter(|&b| b).count();
			let fraction = lit as f32 / (w * h) as f32;
			assert!((fraction - 0.3).abs() < 0.03, "{d:?}: {fraction}");
		}
	}

	#[test]
	fn floyd_steinberg_first_pixels() {
		// 4 gray pixels at 100 with threshold 127: first is off with error 100,
		// 7/16 of which lands on the next pixel (100 + 43.75 > 127 so it turns on).
		let mut luma = vec![100.0; 4];
		let out = dither(&mut luma, 4, 1, 127.0, Dither::FloydSteinberg);
		assert_eq!(out[..2], [false, true]);
	}
}
