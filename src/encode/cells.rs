//! Turning one scaled image into cells. Sub-pixel modes fit a glyph and two colors to each
//! cell, braille dithers to dots, and ascii maps brightness to a ramp.

use super::palette::Quantizer;
use super::{EncodeOptions, dither};
use crate::cell::ASCII_RAMP;
use crate::{Cell, Mode};
use image::RgbImage;

/// Turn one scaled image into cells for the mode.
pub(super) fn image_cells(img: &RgbImage, mode: Mode, opts: &EncodeOptions, quant: &mut Quantizer, black: u8) -> Vec<Cell> {
	match mode {
		Mode::Ascii => ascii_cells(img, opts, quant, black),
		Mode::Braille => braille_cells(img, opts, quant, black),
		_ => fitted_cells(img, mode, quant),
	}
}

fn luma(c: [u8; 3]) -> f32 {
	0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
	a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
	c.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

/// Sub-pixel modes: for each cell choose the glyph (which sub-pixels use the foreground)
/// and the two colors that minimize squared color error.
///
/// The highest sub-pixel is never in the foreground set: swapping foreground and
/// background gives the same picture, so this halves the search.
fn fitted_cells(img: &RgbImage, mode: Mode, quant: &mut Quantizer) -> Vec<Cell> {
	let (ppx, ppy) = mode.pixels_per_cell();
	let n = (ppx * ppy) as usize;
	let (cols, rows) = (img.width() / ppx, img.height() / ppy);
	let candidates = 1usize << (n - 1);

	let mut cells = Vec::with_capacity((cols * rows) as usize);
	let mut px = [[0f32; 3]; 8];
	let mut sums = [[0f32; 3]; 128]; // sums[m] = total color of the sub-pixels in mask m

	for row in 0..rows {
		for col in 0..cols {
			let mut total = [0f32; 3];
			for y in 0..ppy {
				for x in 0..ppx {
					let c = img.get_pixel(col * ppx + x, row * ppy + y).0.map(|v| v as f32);
					px[mode.bit(x, y) as usize] = c;
					for k in 0..3 {
						total[k] += c[k];
					}
				}
			}

			let n_f = n as f32;
			let mut best = (dot(total, total) / n_f, 0usize); // (score, mask); mask 0 = one color
			for m in 1..candidates {
				let low = m.trailing_zeros() as usize;
				let prev = sums[m & (m - 1)];
				sums[m] = [prev[0] + px[low][0], prev[1] + px[low][1], prev[2] + px[low][2]];

				let k = m.count_ones() as f32;
				let fg = sums[m];
				let bg = [total[0] - fg[0], total[1] - fg[1], total[2] - fg[2]];
				// Squared error = sum|c|^2 - sum over groups of |group sum|^2 / group size,
				// so maximizing this score minimizes the error.
				let score = dot(fg, fg) / k + dot(bg, bg) / (n_f - k);
				if score > best.0 + 1e-3 {
					best = (score, m);
				}
			}

			let (_, mask) = best;
			let cell = if mask == 0 {
				let i = quant.index(to_u8(total.map(|v| v / n_f)));
				Cell { glyph: 0, fg: i, bg: i }
			} else {
				let k = mask.count_ones() as f32;
				let fg = quant.index(to_u8(sums[mask].map(|v| v / k)));
				let bg_sum = [total[0] - sums[mask][0], total[1] - sums[mask][1], total[2] - sums[mask][2]];
				let bg = quant.index(to_u8(bg_sum.map(|v| v / (n_f - k))));
				if fg == bg { Cell { glyph: 0, fg, bg } } else { Cell { glyph: mask as u8, fg, bg } }
			};
			cells.push(cell);
		}
	}
	cells
}

/// Braille: dither the luma plane to dots, color each cell by the mean of its lit pixels.
fn braille_cells(img: &RgbImage, opts: &EncodeOptions, quant: &mut Quantizer, black: u8) -> Vec<Cell> {
	let mode = Mode::Braille;
	let (w, h) = (img.width() as usize, img.height() as usize);
	let mut plane: Vec<f32> = img
		.pixels()
		.map(|p| {
			let l = luma(p.0);
			if opts.invert { 255.0 - l } else { l }
		})
		.collect();
	let lit = dither::dither(&mut plane, w, h, opts.threshold as f32, opts.dither);

	let (cols, rows) = (img.width() / 2, img.height() / 4);
	let mut cells = Vec::with_capacity((cols * rows) as usize);
	for row in 0..rows {
		for col in 0..cols {
			let (mut mask, mut count, mut sum) = (0u8, 0f32, [0f32; 3]);
			for y in 0..4 {
				for x in 0..2 {
					let (px, py) = ((col * 2 + x) as usize, (row * 4 + y) as usize);
					if lit[py * w + px] {
						mask |= 1 << mode.bit(x, y);
						count += 1.0;
						let c = img.get_pixel(px as u32, py as u32).0;
						for k in 0..3 {
							sum[k] += c[k] as f32;
						}
					}
				}
			}
			let fg = if count > 0.0 { quant.index(to_u8(sum.map(|v| v / count))) } else { black };
			cells.push(Cell { glyph: mask, fg, bg: black });
		}
	}
	cells
}

/// Ascii: one character per pixel, chosen by brightness and drawn in the pixel's color.
fn ascii_cells(img: &RgbImage, opts: &EncodeOptions, quant: &mut Quantizer, black: u8) -> Vec<Cell> {
	let top = (ASCII_RAMP.len() - 1) as f32;
	img.pixels()
		.map(|p| {
			let level = (luma(p.0) / 255.0 * top).round() as u8;
			let glyph = if opts.invert { top as u8 - level } else { level };
			Cell { glyph, fg: quant.index(p.0), bg: black }
		})
		.collect()
}
