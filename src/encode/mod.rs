//! Convert images into `.cvid` data.

mod cells;
mod dither;
mod frame;
mod palette;
pub mod source;

pub use dither::Dither;
pub use frame::RgbaFrame;

use crate::format::DEFAULT_ZSTD_LEVEL;
use crate::{Cell, Clip, Compression, Error, Mode, Rgb, Writer};
use cells::image_cells;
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
	/// How to compress the frame data. Reading the file then needs clivid's `lz4` or `zstd` feature.
	/// Writing zstd needs the `zstd-write` feature, which `encode` does not turn on.
	pub compression: Compression,
	/// The zstd level, 1 to 22. It only matters with [`Compression::Zstd`].
	pub zstd_level: i32,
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
		set compression: Compression,
		set zstd_level: i32,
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
			compression: Compression::None,
			zstd_level: DEFAULT_ZSTD_LEVEL,
			dither: Dither::FloydSteinberg,
			threshold: 127,
			invert: false,
		}
	}
}

/// Encode one or more frames, each shown for its own delay (0 = the default delay).
///
/// All frames are scaled to the size derived from the first one. This holds every frame in
/// memory; for a long video build an [`Encoder`] and push the frames one at a time.
pub fn encode(frames: &[RgbaFrame], opts: &EncodeOptions) -> crate::Result<Vec<u8>> {
	let Some(first) = frames.first() else {
		return Err(Error::NoFrames);
	};
	// Every frame is in memory anyway, so scale each once and use it for both the palette and
	// the cells, instead of scaling twice as `Encoder::new` followed by `push` would.
	let (cols, rows) = fit(first.width(), first.height(), opts);
	let (ppx, ppy) = opts.mode.pixels_per_cell();
	let scaled: Vec<RgbImage> = frames.iter().map(|f| scale(f.image(), cols * ppx, rows * ppy)).collect();
	let mut encoder = Encoder::start(cols, rows, scaled.iter(), opts)?;
	for (img, frame) in scaled.iter().zip(frames) {
		encoder.push_scaled(img, frame.delay_ms())?;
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
/// use clivid::encode::{EncodeOptions, Encoder, RgbaFrame};
///
/// # fn main() -> clivid::Result<()> {
/// let frames = (0..3u8)
///     .map(|i| RgbaFrame::new(40, 20, [i * 80, 40, 200, 255].repeat(40 * 20), 100))
///     .collect::<Result<Vec<_>, _>>()?;
/// let opts = EncodeOptions::default().max_cols(20).max_rows(5);
///
/// let mut encoder = Encoder::new(40, 20, &frames, &opts)?;
/// for frame in &frames {
///     encoder.push(frame)?;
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
	/// can be owned frames or references, and there must be at least one
	/// ([`Error::NoFrames`] otherwise).
	pub fn new<I>(width: u32, height: u32, samples: I, opts: &EncodeOptions) -> crate::Result<Encoder>
	where
		I: IntoIterator,
		I::IntoIter: ExactSizeIterator,
		I::Item: Borrow<RgbaFrame>,
	{
		let samples = samples.into_iter();
		let (cols, rows) = fit(width, height, opts);
		let (ppx, ppy) = opts.mode.pixels_per_cell();
		Self::start(cols, rows, samples.map(|frame| scale(frame.borrow().image(), cols * ppx, rows * ppy)), opts)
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
			.zstd_level(opts.zstd_level)
			.compression(opts.compression)?;
		Ok(Encoder { opts: opts.clone(), width, height, quant: Quantizer::new(palette), black, writer })
	}

	/// Encode one more frame, shown for its own delay (0 = the default delay).
	pub fn push(&mut self, frame: &RgbaFrame) -> crate::Result<()> {
		self.push_scaled(&scale(frame.image(), self.width, self.height), frame.delay_ms())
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
///
/// Fails with [`Error::InvalidOption`], leaving the clip as it was, when `max_cols` or
/// `max_rows` is 0 or the clip has no cells.
pub fn resize(clip: &mut Clip, max_cols: u16, max_rows: u16, opts: &EncodeOptions) -> crate::Result<()> {
	if max_cols == 0 || max_rows == 0 {
		return Err(Error::InvalidOption("the size limits must be at least 1 cell"));
	}
	if clip.cols == 0 || clip.rows == 0 {
		return Err(Error::InvalidOption("the clip has no cells to resize"));
	}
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
	Ok(())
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

#[cfg(test)]
mod tests;
