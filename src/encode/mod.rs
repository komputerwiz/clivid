//! Convert images into `.cvid` data.

mod palette;
pub mod source;

use crate::{Cell, Error, Mode, Rgb, Writer};
use image::{RgbImage, RgbaImage, imageops::FilterType};
use palette::{Quantizer, median_cut};

#[derive(Clone, Debug)]
pub struct EncodeOptions {
	/// Maximum output size in terminal cells. The image keeps its aspect ratio.
	pub max_cols: u16,
	pub max_rows: u16,
	/// Palette size, 2..=256.
	pub colors: u16,
	pub keyframe_interval: u32,
	/// Delay for frames that don't carry their own.
	pub default_delay_ms: u16,
}

impl Default for EncodeOptions {
	fn default() -> Self {
		Self {
			max_cols: 80,
			max_rows: 24,
			colors: 256,
			keyframe_interval: 60,
			default_delay_ms: 100,
		}
	}
}

/// Encode one or more frames (each with a delay in ms; 0 = default) as half-block cells.
///
/// All frames are scaled to the size derived from the first one.
pub fn encode(frames: &[(RgbaImage, u16)], opts: &EncodeOptions) -> crate::Result<Vec<u8>> {
	let Some((first, _)) = frames.first() else {
		return Err(Error::Corrupt("no frames to encode"));
	};
	let mode = Mode::HalfBlock;
	let (px_w, px_h) = fit(first.width(), first.height(), opts, mode);
	let cols = px_w.div_ceil(mode.pixels_per_cell().0);
	let rows = px_h.div_ceil(mode.pixels_per_cell().1);

	let scaled: Vec<RgbImage> = frames.iter().map(|(img, _)| scale(img, px_w, px_h)).collect();
	let palette = build_palette(&scaled, opts.colors.clamp(2, 256) as usize);
	let mut quant = Quantizer::new(&palette);

	let mut writer = Writer::new(mode, cols as u16, rows as u16, palette.clone(), opts.default_delay_ms)?
		.keyframe_interval(opts.keyframe_interval);
	for (img, (_, delay)) in scaled.iter().zip(frames) {
		let cells = half_block_cells(img, cols, rows, &mut quant);
		writer.push_frame(&cells, *delay)?;
	}
	Ok(writer.finish())
}

/// Largest pixel size that fits in the cell budget while keeping the aspect ratio.
fn fit(width: u32, height: u32, opts: &EncodeOptions, mode: Mode) -> (u32, u32) {
	let (ppx, ppy) = mode.pixels_per_cell();
	let max_w = opts.max_cols.max(1) as f64 * ppx as f64;
	let max_h = opts.max_rows.max(1) as f64 * ppy as f64;
	// Cells are about twice as tall as wide, so sub-pixels are square in half-block mode.
	let scale = (max_w / width as f64).min(max_h / height as f64);
	let w = ((width as f64 * scale).round() as u32).clamp(1, max_w as u32);
	let h = ((height as f64 * scale).round() as u32).clamp(1, max_h as u32);
	(w, h)
}

/// Resize and flatten transparency onto black.
fn scale(img: &RgbaImage, width: u32, height: u32) -> RgbImage {
	let resized = if img.dimensions() == (width, height) {
		img.clone()
	} else {
		image::imageops::resize(img, width, height, FilterType::Lanczos3)
	};
	RgbImage::from_fn(width, height, |x, y| {
		let [r, g, b, a] = resized.get_pixel(x, y).0;
		let blend = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
		image::Rgb([blend(r), blend(g), blend(b)])
	})
}

fn build_palette(images: &[RgbImage], colors: usize) -> Vec<Rgb> {
	const MAX_SAMPLES: usize = 1 << 18;
	let total: usize = images.iter().map(|i| (i.width() * i.height()) as usize).sum();
	let stride = total.div_ceil(MAX_SAMPLES).max(1);
	let mut samples: Vec<[u8; 3]> = images
		.iter()
		.flat_map(|i| i.pixels())
		.step_by(stride)
		.map(|p| p.0)
		.collect();
	median_cut(&mut samples, colors)
}

fn half_block_cells(img: &RgbImage, cols: u32, rows: u32, quant: &mut Quantizer) -> Vec<Cell> {
	let mut cells = Vec::with_capacity((cols * rows) as usize);
	for row in 0..rows {
		for col in 0..cols {
			let top = quant.index(img.get_pixel(col, row * 2).0);
			// An odd pixel height leaves the last bottom row empty; repeat the top pixel.
			let bottom = if row * 2 + 1 < img.height() {
				quant.index(img.get_pixel(col, row * 2 + 1).0)
			} else {
				top
			};
			cells.push(if top == bottom {
				Cell { glyph: 0, fg: top, bg: top }
			} else {
				// glyph bit 0 is the top half, drawn in the foreground colour.
				Cell { glyph: 1, fg: top, bg: bottom }
			});
		}
	}
	cells
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Video;

	#[test]
	fn encodes_two_tone_image() {
		// Left half red, right half blue, 4x4 pixels -> 4 cols x 2 rows.
		let img = RgbaImage::from_fn(4, 4, |x, _| {
			if x < 2 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) }
		});
		let opts = EncodeOptions { max_cols: 4, max_rows: 2, ..Default::default() };
		let bytes = encode(&[(img, 0)], &opts).unwrap();

		let video = Video::parse(&bytes).unwrap();
		assert_eq!((video.header().cols, video.header().rows), (4, 2));
		let mut dec = video.decoder();
		dec.apply(&video.frames().next().unwrap().unwrap()).unwrap();
		let left = dec.cell(0, 0);
		let right = dec.cell(3, 0);
		assert_eq!(video.color(left.fg), Rgb::new(255, 0, 0));
		assert_eq!(video.color(right.fg), Rgb::new(0, 0, 255));
	}

	#[test]
	fn animated_gif_keeps_frames_and_delays() {
		use crate::FrameKind;
		use image::{Delay, Frame, codecs::gif::GifEncoder};
		use std::io::Cursor;
		use std::time::Duration;

		// A white square sliding across a black 16x16 canvas, 30ms then 70ms then 120ms.
		let delays = [30u64, 70, 120];
		let mut buf = Vec::new();
		{
			let mut enc = GifEncoder::new(&mut buf);
			for (n, ms) in delays.iter().enumerate() {
				let img = RgbaImage::from_fn(16, 16, |x, y| {
					let on = (x as usize) >= n * 4 && (x as usize) < n * 4 + 4 && y < 4;
					if on { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) }
				});
				enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_saturating_duration(Duration::from_millis(*ms))))
					.unwrap();
			}
		}

		let frames = source::load_from_reader(Cursor::new(buf)).unwrap();
		assert_eq!(frames.len(), 3);
		// GIF stores centiseconds, so allow rounding to 10ms.
		for ((_, got), want) in frames.iter().zip(delays) {
			assert!((*got as i64 - want as i64).abs() <= 10, "{got} vs {want}");
		}

		let opts = EncodeOptions { max_cols: 16, max_rows: 8, ..Default::default() };
		let bytes = encode(&frames, &opts).unwrap();
		let video = Video::parse(&bytes).unwrap();
		assert_eq!(video.header().frame_count, 3);
		let decoded: Vec<_> = video.frames().collect::<Result<_, _>>().unwrap();
		assert_eq!(decoded[0].kind, FrameKind::Key);
		assert_eq!(decoded[1].kind, FrameKind::Delta);
		assert!(decoded[1].delay_ms != decoded[2].delay_ms);
	}

	#[test]
	fn fit_keeps_aspect_ratio() {
		let opts = EncodeOptions { max_cols: 80, max_rows: 24, ..Default::default() };
		// 160x90 into 80x48 sub-pixels: width-limited.
		assert_eq!(fit(160, 90, &opts, Mode::HalfBlock), (80, 45));
		// Tall image is height-limited.
		assert_eq!(fit(10, 100, &opts, Mode::HalfBlock), (5, 48));
	}
}
