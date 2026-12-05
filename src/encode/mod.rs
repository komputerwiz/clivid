//! Convert images into `.cvid` data.

mod dither;
mod palette;
pub mod source;

pub use dither::Dither;

use crate::cell::ASCII_RAMP;
use crate::{Cell, Clip, Error, Mode, Rgb, Writer};
use image::{RgbImage, RgbaImage, imageops::FilterType};
use palette::{Quantizer, median_cut};
use std::borrow::Borrow;

/// Settings for [`encode`]. Build one with [`Default`] and the setter methods.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct EncodeOptions {
	/// How cells are drawn.
	/// The render mode.
	pub mode: Mode,
	/// Maximum output size in terminal cells. The image keeps its aspect ratio.
	pub max_cols: u16,
	/// See `max_cols`.
	pub max_rows: u16,
	/// Palette size, 2..=256.
	pub colors: u16,
	/// Frames between forced key frames.
	pub keyframe_interval: u32,
	/// Delay for frames that don't carry their own.
	pub default_delay_ms: u16,
	/// Times the video should play (0 = forever); stored in the file as a default.
	pub loops: u16,
	/// Compress the frame data with LZ4. Reading the file then needs clivid's `lz4` feature.
	pub lz4: bool,
	/// Braille only: error diffusion used to choose which dots are lit.
	pub dither: Dither,
	/// Braille only: luma (0..=255) above which a dot is lit.
	pub threshold: u8,
	/// Braille: light dark pixels instead of bright ones. Ascii: reverse the ramp.
	pub invert: bool,
}

impl EncodeOptions {
	setters! {
		set mode: Mode,
		set max_cols: u16,
		set max_rows: u16,
		set colors: u16,
		set keyframe_interval: u32,
		set default_delay_ms: u16,
		set loops: u16,
		set lz4: bool,
		set dither: Dither,
		set threshold: u8,
		set invert: bool,
	}
}

impl Default for EncodeOptions {
	fn default() -> Self {
		Self {
			mode: Mode::HalfBlock,
			max_cols: 80,
			max_rows: 24,
			colors: 256,
			keyframe_interval: 60,
			default_delay_ms: 100,
			loops: 0,
			lz4: false,
			dither: Dither::FloydSteinberg,
			threshold: 127,
			invert: false,
		}
	}
}

/// Encode one or more frames (each with a delay in ms; 0 = default).
///
/// All frames are scaled to the size derived from the first one. This holds every frame in
/// memory; for a long video build an [`Encoder`] and push the frames one at a time.
pub fn encode(frames: &[(RgbaImage, u16)], opts: &EncodeOptions) -> crate::Result<Vec<u8>> {
	let Some((first, _)) = frames.first() else {
		return Err(Error::NoFrames);
	};
	// Every frame is in memory anyway, so scale each once and use it for both the palette and
	// the cells, instead of scaling twice as `Encoder::new` followed by `push` would.
	let (cols, rows) = fit(first.width(), first.height(), opts);
	let (ppx, ppy) = opts.mode.pixels_per_cell();
	let scaled: Vec<RgbImage> = frames.iter().map(|(img, _)| scale(img, cols * ppx, rows * ppy)).collect();
	let mut encoder = Encoder::start(cols, rows, scaled.iter(), opts)?;
	for (img, (_, delay)) in scaled.iter().zip(frames) {
		encoder.push_scaled(img, *delay)?;
	}
	Ok(encoder.finish())
}

/// Encodes frames one at a time, so a long video never has to be in memory all at once.
///
/// The palette is shared by every frame and is written at the start of the file, so it has to
/// be chosen before the first frame is encoded. [`Encoder::new`] builds it from sample frames:
/// all of them for a short clip, or an even spread for a long one. Frames pushed later are
/// quantized to that palette, so colors that no sample had are matched to the nearest one.
///
/// ```
/// use clivid::encode::{EncodeOptions, Encoder};
/// use image::RgbaImage;
///
/// # fn main() -> clivid::Result<()> {
/// let frames: Vec<RgbaImage> = (0..3u8).map(|i| RgbaImage::from_pixel(40, 20, image::Rgba([i * 80, 40, 200, 255]))).collect();
/// let opts = EncodeOptions::default().max_cols(20).max_rows(5);
///
/// let mut encoder = Encoder::new(40, 20, frames.iter(), &opts)?;
/// for frame in &frames {
///     encoder.push(frame, 100)?;
/// }
/// let bytes = encoder.finish();
/// assert_eq!(clivid::Video::parse(&bytes)?.header().frame_count, 3);
/// # Ok(())
/// # }
/// ```
pub struct Encoder {
	opts: EncodeOptions,
	/// Pixel size every frame is scaled to.
	width: u32,
	height: u32,
	quant: Quantizer<'static>,
	black: u8,
	writer: Writer,
}

impl Encoder {
	/// Start a file. The cell size is the largest that fits `opts` for a source of
	/// `width` x `height` pixels, and every frame pushed later is scaled to it.
	///
	/// The palette is built from `samples`, which are scaled the same way as pushed frames. They
	/// can be owned images or references, and there must be at least one
	/// ([`Error::NoFrames`] otherwise).
	pub fn new<I>(width: u32, height: u32, samples: I, opts: &EncodeOptions) -> crate::Result<Encoder>
	where
		I: IntoIterator,
		I::IntoIter: ExactSizeIterator,
		I::Item: Borrow<RgbaImage>,
	{
		let samples = samples.into_iter();
		let (cols, rows) = fit(width, height, opts);
		let (ppx, ppy) = opts.mode.pixels_per_cell();
		Self::start(cols, rows, samples.map(|img| scale(img.borrow(), cols * ppx, rows * ppy)), opts)
	}

	/// Start a file of `cols` x `rows` cells with a palette built from `scaled`, images that
	/// are already at the pixel size of the cell grid.
	fn start<I>(cols: u32, rows: u32, scaled: I, opts: &EncodeOptions) -> crate::Result<Encoder>
	where
		I: ExactSizeIterator,
		I::Item: Borrow<RgbImage>,
	{
		if scaled.len() == 0 {
			return Err(Error::NoFrames);
		}
		let mode = opts.mode;
		let (ppx, ppy) = mode.pixels_per_cell();
		let (width, height) = (cols * ppx, rows * ppy);

		// Braille and Ascii cells need a black background, so make sure black is in the palette.
		let needs_black = !mode.is_two_color();
		let colors = opts.colors.clamp(2, 256) as usize;
		let mut palette = build_palette(scaled, (width * height) as usize, colors - needs_black as usize);
		let black = black_index(&mut palette, needs_black);

		let writer = Writer::new(mode, cols as u16, rows as u16, palette.clone(), opts.default_delay_ms)?
			.keyframe_interval(opts.keyframe_interval)
			.loop_count(opts.loops)
			.lz4(opts.lz4);
		Ok(Encoder { opts: opts.clone(), width, height, quant: Quantizer::new(palette), black, writer })
	}

	/// Encode one more frame, shown for `delay_ms` (0 = the default delay).
	pub fn push(&mut self, frame: &RgbaImage, delay_ms: u16) -> crate::Result<()> {
		self.push_scaled(&scale(frame, self.width, self.height), delay_ms)
	}

	/// Encode a frame that is already at the pixel size of the cell grid.
	fn push_scaled(&mut self, img: &RgbImage, delay_ms: u16) -> crate::Result<()> {
		let cells = image_cells(img, self.opts.mode, &self.opts, &mut self.quant, self.black);
		self.writer.push_frame(&cells, delay_ms)
	}

	/// Finish the file and return its bytes.
	pub fn finish(self) -> Vec<u8> {
		self.writer.finish()
	}
}

/// Index of black in the palette, adding it when a mode that needs a black background
/// finds none. A full palette cannot grow, so the nearest color to black stands in.
fn black_index(palette: &mut Vec<Rgb>, needs_black: bool) -> u8 {
	if let Some(i) = palette.iter().position(|&c| c == Rgb::default()) {
		return i as u8;
	}
	if !needs_black {
		return 0;
	}
	if palette.len() < 256 {
		palette.push(Rgb::default());
		return (palette.len() - 1) as u8;
	}
	Quantizer::new(&palette[..]).index([0, 0, 0])
}

/// Turn one scaled image into cells for the mode.
fn image_cells(img: &RgbImage, mode: Mode, opts: &EncodeOptions, quant: &mut Quantizer, black: u8) -> Vec<Cell> {
	match mode {
		Mode::Ascii => ascii_cells(img, opts, quant, black),
		Mode::Braille => braille_cells(img, opts, quant, black),
		_ => fitted_cells(img, mode, quant),
	}
}

/// Draw a cell grid as an image with one pixel per sub-pixel: a lit sub-pixel takes the
/// cell's foreground color and the others its background. Ascii cells are one pixel in
/// their foreground color, since their glyph is a brightness rather than a mask.
fn rasterize(mode: Mode, cols: u16, rows: u16, palette: &[Rgb], cells: &[Cell]) -> RgbImage {
	let (ppx, ppy) = mode.pixels_per_cell();
	let color = |i: u8| palette.get(i as usize).map_or([0, 0, 0], |c| [c.r, c.g, c.b]);
	RgbImage::from_fn(cols as u32 * ppx, rows as u32 * ppy, |px, py| {
		let cell = cells[(py / ppy) as usize * cols as usize + (px / ppx) as usize];
		if mode == Mode::Ascii {
			return image::Rgb(color(cell.fg));
		}
		let lit = cell.glyph >> mode.bit(px % ppx, py % ppy) & 1 == 1;
		image::Rgb(color(if lit { cell.fg } else { cell.bg }))
	})
}

/// Change the size of every frame of a clip.
///
/// Each frame is drawn back to sub-pixels, scaled, and fitted to cells again using the clip's
/// existing palette. The new size is the largest that fits `max_cols` x `max_rows` while keeping
/// the aspect ratio (it may be larger than the old one). Only the dither, threshold and invert
/// options are read from `opts`; they matter for braille and ascii and should match the settings
/// the file was encoded with, since the file does not record them.
pub fn resize(clip: &mut Clip, max_cols: u16, max_rows: u16, opts: &EncodeOptions) {
	let mode = clip.mode;
	let (ppx, ppy) = mode.pixels_per_cell();
	let size_opts = EncodeOptions { max_cols, max_rows, ..opts.clone() };
	// A cell is twice as tall as it is wide, so the old size in square pixels is cols x 2*rows.
	let (cols, rows) = fit(clip.cols as u32, clip.rows as u32 * 2, &size_opts);
	let (width, height) = (cols * ppx, rows * ppy);

	let black = black_index(&mut clip.palette, !mode.is_two_color());
	let mut quant = Quantizer::new(&clip.palette);
	let mut frames = Vec::with_capacity(clip.frames.len());
	for frame in &clip.frames {
		let img = rasterize(mode, clip.cols, clip.rows, &clip.palette, &frame.cells);
		let img =
			if img.dimensions() == (width, height) { img } else { image::imageops::resize(&img, width, height, FilterType::Lanczos3) };
		frames.push(image_cells(&img, mode, opts, &mut quant, black));
	}
	for (frame, cells) in clip.frames.iter_mut().zip(frames) {
		frame.cells = cells;
	}
	clip.cols = cols as u16;
	clip.rows = rows as u16;
}

/// Largest size in cells that fits the budget while keeping the aspect ratio.
///
/// A terminal cell is about twice as tall as it is wide, so an image of
/// `width x height` pixels covers `s * width` columns and `s * height / 2` rows.
fn fit(width: u32, height: u32, opts: &EncodeOptions) -> (u32, u32) {
	let max_cols = opts.max_cols.max(1) as f64;
	let max_rows = opts.max_rows.max(1) as f64;
	let s = (max_cols / width as f64).min(max_rows * 2.0 / height as f64);
	let cols = ((width as f64 * s).round() as u32).clamp(1, max_cols as u32);
	let rows = ((height as f64 * s / 2.0).round() as u32).clamp(1, max_rows as u32);
	(cols, rows)
}

/// Pixel size an image of `width x height` is encoded at; useful for asking a video
/// decoder to scale frames up front instead of decoding at full size.
pub(crate) fn pixel_size(width: u32, height: u32, opts: &EncodeOptions) -> (u32, u32) {
	let (cols, rows) = fit(width, height, opts);
	let (ppx, ppy) = opts.mode.pixels_per_cell();
	(cols * ppx, rows * ppy)
}

/// Resize and flatten transparency onto black.
fn scale(img: &RgbaImage, width: u32, height: u32) -> RgbImage {
	let resized;
	let src = if img.dimensions() == (width, height) {
		img
	} else {
		resized = image::imageops::resize(img, width, height, FilterType::Lanczos3);
		&resized
	};
	RgbImage::from_fn(width, height, |x, y| {
		let [r, g, b, a] = src.get_pixel(x, y).0;
		let blend = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
		image::Rgb([blend(r), blend(g), blend(b)])
	})
}

/// Choose `colors` colors for images that are produced one at a time. `pixels` is the pixel
/// count of each image and `images.len()` how many there are, which fixes how sparsely to sample
/// (at most about 2^18 pixels are kept) without holding the images.
fn build_palette<I>(images: I, pixels: usize, colors: usize) -> Vec<Rgb>
where
	I: ExactSizeIterator,
	I::Item: Borrow<RgbImage>,
{
	const MAX_SAMPLES: usize = 1 << 18;
	let total = images.len() * pixels;
	let stride = total.div_ceil(MAX_SAMPLES).max(1);
	let mut samples: Vec<[u8; 3]> = Vec::with_capacity(total.min(MAX_SAMPLES) + 1);
	// Take every `stride`th pixel of the images laid end to end.
	let (mut base, mut next) = (0usize, 0usize);
	for img in images {
		let raw = img.borrow().as_raw();
		while next < base + pixels {
			let at = (next - base) * 3;
			samples.push([raw[at], raw[at + 1], raw[at + 2]]);
			next += stride;
		}
		base += pixels;
	}
	median_cut(&mut samples, colors)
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

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Video;

	fn opts(mode: Mode, cols: u16, rows: u16) -> EncodeOptions {
		EncodeOptions { mode, max_cols: cols, max_rows: rows, ..Default::default() }
	}

	fn decode_first(bytes: &[u8]) -> (Video<'_>, crate::format::Decoder) {
		let video = Video::parse(bytes).unwrap();
		let mut dec = video.decoder();
		dec.apply(&video.frames().next().unwrap().unwrap()).unwrap();
		(video, dec)
	}

	const WHITE: Rgb = Rgb::new(255, 255, 255);
	const BLACK: Rgb = Rgb::new(0, 0, 0);

	/// Frames with a moving gradient, in colors that change from frame to frame.
	fn gradient_frames(count: u8) -> Vec<(RgbaImage, u16)> {
		(0..count)
			.map(|n| {
				(
					RgbaImage::from_fn(24, 16, |x, y| {
						image::Rgba([(x * 8 + n as u32 * 10).min(255) as u8, (y * 14) as u8, 255 - n * 30, 255])
					}),
					40 + n as u16,
				)
			})
			.collect()
	}

	#[test]
	fn an_encoder_fed_every_frame_matches_encode() {
		let frames = gradient_frames(5);
		for mode in Mode::ALL {
			for lz4 in [false, true] {
				let o = opts(mode, 12, 4).lz4(lz4);
				let mut encoder = Encoder::new(24, 16, frames.iter().map(|(img, _)| img), &o).unwrap();
				for (img, delay) in &frames {
					encoder.push(img, *delay).unwrap();
				}
				assert_eq!(encoder.finish(), encode(&frames, &o).unwrap(), "{} lz4={lz4}", mode.name());
			}
		}
	}

	#[test]
	fn an_encoder_takes_owned_samples_and_a_subset_of_the_frames() {
		let frames = gradient_frames(6);
		let o = opts(Mode::Quadrant, 12, 4).colors(16);
		// Samples from the first and last frame only; every frame is still encoded.
		let samples = vec![frames[0].0.clone(), frames[5].0.clone()];
		let mut encoder = Encoder::new(24, 16, samples, &o).unwrap();
		for (img, delay) in &frames {
			encoder.push(img, *delay).unwrap();
		}
		let bytes = encoder.finish();
		let video = Video::parse(&bytes).unwrap();
		assert_eq!(video.header().frame_count, 6);
		assert!(video.palette_len() <= 16);
		let delays: Vec<u16> = video.frames().map(|f| f.unwrap().delay_ms).collect();
		assert_eq!(delays, [40, 41, 42, 43, 44, 45]);
		let mut dec = video.decoder();
		for frame in video.frames() {
			dec.apply(&frame.unwrap()).unwrap();
		}
	}

	#[test]
	fn an_encoder_needs_at_least_one_sample() {
		let none: Vec<RgbaImage> = Vec::new();
		assert!(matches!(Encoder::new(4, 4, none, &opts(Mode::HalfBlock, 4, 2)), Err(Error::NoFrames)));
	}

	#[test]
	fn encodes_two_tone_image() {
		// Left half red, right half blue, 4x4 pixels -> 4 cols x 2 rows.
		let img = RgbaImage::from_fn(4, 4, |x, _| if x < 2 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
		let bytes = encode(&[(img, 0)], &opts(Mode::HalfBlock, 4, 2)).unwrap();

		let (video, dec) = decode_first(&bytes);
		assert_eq!((video.header().cols, video.header().rows), (4, 2));
		assert_eq!(video.color(dec.cell(0, 0).fg), Rgb::new(255, 0, 0));
		assert_eq!(video.color(dec.cell(3, 0).fg), Rgb::new(0, 0, 255));
	}

	#[test]
	fn sub_pixel_modes_recover_a_pattern() {
		// One cell whose sub-pixels 0 and 2 (in the mode's bit order) are white on black.
		for mode in [Mode::HalfBlock, Mode::Quadrant, Mode::Sextant, Mode::Octant] {
			let pattern = 0b0101u8 & (mode.glyph_count() - 1) as u8;
			let (ppx, ppy) = mode.pixels_per_cell();
			let img = RgbaImage::from_fn(ppx, ppy, |x, y| {
				if pattern >> mode.bit(x, y) & 1 == 1 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) }
			});
			let bytes = encode(&[(img, 0)], &opts(mode, 1, 1)).unwrap();
			let (video, dec) = decode_first(&bytes);
			assert_eq!((video.header().cols, video.header().rows), (1, 1), "{mode:?}");
			let cell = dec.cell(0, 0);
			assert_eq!(cell.glyph, pattern, "{mode:?}");
			assert_eq!(video.color(cell.fg), WHITE, "{mode:?}");
			assert_eq!(video.color(cell.bg), BLACK, "{mode:?}");
		}
	}

	#[test]
	fn sub_pixel_fit_picks_better_of_two_splits() {
		// Three dark pixels and one bright pixel in a quadrant cell: the lone bright pixel
		// should become the foreground, not be averaged away.
		let img = RgbaImage::from_fn(
			2,
			2,
			|x, y| {
				if (x, y) == (1, 1) { image::Rgba([200, 200, 0, 255]) } else { image::Rgba([10, 10, 10, 255]) }
			},
		);
		let bytes = encode(&[(img, 0)], &opts(Mode::Quadrant, 1, 1)).unwrap();
		let (video, dec) = decode_first(&bytes);
		let cell = dec.cell(0, 0);
		// The bottom-right pixel is the highest bit, so it ends up in the background.
		assert_eq!(cell.glyph, 0b0111);
		assert_eq!(video.color(cell.fg), Rgb::new(10, 10, 10));
		assert_eq!(video.color(cell.bg), Rgb::new(200, 200, 0));
	}

	#[test]
	fn braille_lights_bright_pixels() {
		// 2x4 pixels: left column white, right column black.
		let img = RgbaImage::from_fn(2, 4, |x, _| if x == 0 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) });
		let mut o = opts(Mode::Braille, 1, 1);
		o.dither = Dither::None;
		let bytes = encode(&[(img.clone(), 0)], &o).unwrap();
		let (video, dec) = decode_first(&bytes);
		let cell = dec.cell(0, 0);
		assert_eq!(Mode::Braille.glyph_char(cell.glyph), '⡇'); // dots 1, 2, 3, 7
		assert_eq!(video.color(cell.fg), WHITE);
		assert_eq!(video.color(cell.bg), BLACK);

		o.invert = true;
		let bytes = encode(&[(img, 0)], &o).unwrap();
		let (_, dec) = decode_first(&bytes);
		assert_eq!(Mode::Braille.glyph_char(dec.cell(0, 0).glyph), '⢸'); // dots 4, 5, 6, 8
	}

	#[test]
	fn ascii_maps_brightness_to_ramp() {
		let img = RgbaImage::from_fn(2, 1, |x, _| if x == 0 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255, 255, 255, 255]) });
		let bytes = encode(&[(img, 0)], &opts(Mode::Ascii, 2, 1)).unwrap();
		let (_, dec) = decode_first(&bytes);
		assert_eq!(Mode::Ascii.glyph_char(dec.cell(0, 0).glyph), ' ');
		assert_eq!(Mode::Ascii.glyph_char(dec.cell(1, 0).glyph), '@');
	}

	#[test]
	fn every_mode_produces_a_valid_video() {
		let img = RgbaImage::from_fn(64, 48, |x, y| image::Rgba([(x * 4) as u8, (y * 5) as u8, 128, 255]));
		for mode in Mode::ALL {
			let bytes = encode(&[(img.clone(), 0), (img.clone(), 0)], &opts(mode, 20, 8)).unwrap();
			let video = Video::parse(&bytes).unwrap();
			assert_eq!(video.header().mode, mode);
			let mut dec = video.decoder();
			for frame in video.frames() {
				dec.apply(&frame.unwrap()).unwrap();
			}
			for cell in dec.cells() {
				assert!((cell.glyph as usize) < mode.glyph_count(), "{mode:?}");
				assert!((cell.fg as usize) < video.palette_len() && (cell.bg as usize) < video.palette_len());
			}
		}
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
				enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_saturating_duration(Duration::from_millis(*ms)))).unwrap();
			}
		}

		let frames = source::load_from_reader(Cursor::new(buf)).unwrap();
		assert_eq!(frames.len(), 3);
		// GIF stores centiseconds, so allow rounding to 10ms.
		for ((_, got), want) in frames.iter().zip(delays) {
			assert!((*got as i64 - want as i64).abs() <= 10, "{got} vs {want}");
		}

		let bytes = encode(&frames, &opts(Mode::HalfBlock, 16, 8)).unwrap();
		let video = Video::parse(&bytes).unwrap();
		assert_eq!(video.header().frame_count, 3);
		let decoded: Vec<_> = video.frames().collect::<Result<_, _>>().unwrap();
		assert_eq!(decoded[0].kind, FrameKind::Key);
		assert_eq!(decoded[1].kind, FrameKind::Delta);
		assert!(decoded[1].delay_ms != decoded[2].delay_ms);
	}

	#[test]
	fn encoding_nothing_is_an_error() {
		assert_eq!(encode(&[], &EncodeOptions::default()).unwrap_err(), Error::NoFrames);
	}

	#[test]
	fn rasterizing_and_fitting_again_reproduces_every_mode() {
		let img = RgbaImage::from_fn(24, 24, |x, y| image::Rgba([(x * 10) as u8, (y * 10) as u8, ((x ^ y) * 9) as u8, 255]));
		for mode in [Mode::HalfBlock, Mode::Quadrant, Mode::Sextant, Mode::Octant] {
			let bytes = encode(&[(img.clone(), 0)], &opts(mode, 6, 3)).unwrap();
			let video = Video::parse(&bytes).unwrap();
			let mut clip = Clip::from_video(&video).unwrap();
			let before = clip.frames[0].cells.clone();
			let (cols, rows) = (clip.cols, clip.rows);
			// Resizing to the size it already has must not change what is drawn.
			resize(&mut clip, cols, rows, &EncodeOptions::default());
			assert_eq!((clip.cols, clip.rows), (cols, rows), "{mode:?}");
			let palette = &clip.palette;
			let shown = |cells: &[Cell]| rasterize(mode, cols, rows, palette, cells);
			assert_eq!(shown(&clip.frames[0].cells), shown(&before), "{mode:?}");
		}
	}

	#[test]
	fn resize_keeps_the_aspect_ratio_and_the_budget() {
		let img = RgbaImage::from_fn(160, 90, |x, y| image::Rgba([(x * 2) as u8, (y * 3) as u8, 90, 255]));
		for mode in Mode::ALL {
			let bytes = encode(&[(img.clone(), 0), (img.clone(), 0)], &opts(mode, 40, 12)).unwrap();
			let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
			let ratio = |c: &Clip| c.cols as f64 / (c.rows as f64 * 2.0);
			let before = ratio(&clip);

			resize(&mut clip, 20, 20, &EncodeOptions::default());
			assert!(clip.cols <= 20 && clip.rows <= 20 && clip.cols > 0 && clip.rows > 0, "{mode:?}");
			assert!((ratio(&clip) - before).abs() < 0.2, "{mode:?}: {} vs {before}", ratio(&clip));
			assert_eq!(clip.frames.len(), 2);
			for cell in clip.frames.iter().flat_map(|f| &f.cells) {
				assert!((cell.glyph as usize) < mode.glyph_count(), "{mode:?}");
				assert!((cell.fg as usize) < clip.palette.len() && (cell.bg as usize) < clip.palette.len(), "{mode:?}");
			}
			assert_eq!(clip.frames[0].cells.len(), clip.cols as usize * clip.rows as usize);

			// The result is a valid file.
			let out = clip.to_bytes(&crate::edit::WriteOptions::default()).unwrap();
			Video::parse(&out).unwrap();
		}
	}

	#[test]
	fn resize_can_grow_with_only_one_bound() {
		let img = RgbaImage::from_fn(8, 8, |x, _| if x < 4 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
		let bytes = encode(&[(img, 0)], &opts(Mode::HalfBlock, 4, 2)).unwrap();
		let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
		assert_eq!((clip.cols, clip.rows), (4, 2));
		resize(&mut clip, 8, u16::MAX, &EncodeOptions::default());
		assert_eq!((clip.cols, clip.rows), (8, 4));
		let left = clip.palette[clip.frames[0].cells[0].fg as usize];
		let right = clip.palette[clip.frames[0].cells[7].fg as usize];
		// Scaling blends a little at the edges, so check which color dominates.
		assert!(left.r > 200 && left.b < 60, "{left:?}");
		assert!(right.b > 200 && right.r < 60, "{right:?}");
	}

	#[test]
	fn fit_keeps_aspect_ratio() {
		let o = opts(Mode::HalfBlock, 80, 24);
		// 160x90 is width-limited: 80 columns, 90 * 0.5 / 2 = 22.5 rows.
		assert_eq!(fit(160, 90, &o), (80, 23));
		// A tall image is height-limited.
		assert_eq!(fit(10, 100, &o), (5, 24));
		// The cell budget is never exceeded or collapsed to zero.
		assert_eq!(fit(1000, 1, &o), (80, 1));
	}
}
