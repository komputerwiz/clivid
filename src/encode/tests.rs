//! Unit tests for encoding: the public functions, `Encoder` and `resize`.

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
fn gradient_frames(count: u8) -> Vec<RgbaFrame> {
	(0..count)
		.map(|n| {
			let img =
				RgbaImage::from_fn(24, 16, |x, y| image::Rgba([(x * 8 + n as u32 * 10).min(255) as u8, (y * 14) as u8, 255 - n * 30, 255]));
			RgbaFrame::from_image(img, 40 + n as u16)
		})
		.collect()
}

/// A frame with the default delay.
fn frame(img: RgbaImage) -> RgbaFrame {
	RgbaFrame::from_image(img, 0)
}

#[test]
fn an_encoder_fed_every_frame_matches_encode() {
	let frames = gradient_frames(5);
	for mode in Mode::ALL {
		let mut methods = vec![Compression::None, Compression::Lz4];
		if cfg!(feature = "zstd-write") {
			methods.push(Compression::Zstd);
		}
		for compression in methods {
			let o = opts(mode, 12, 4).compression(compression);
			let mut encoder = Encoder::new(24, 16, &frames, &o).unwrap();
			for f in &frames {
				encoder.push(f).unwrap();
			}
			assert_eq!(encoder.finish(), encode(&frames, &o).unwrap(), "{} {compression:?}", mode.name());
		}
	}
}

#[test]
fn an_encoder_takes_owned_samples_and_a_subset_of_the_frames() {
	let frames = gradient_frames(6);
	let o = opts(Mode::Quadrant, 12, 4).colors(16);
	// Samples from the first and last frame only; every frame is still encoded.
	let samples = vec![frames[0].clone(), frames[5].clone()];
	let mut encoder = Encoder::new(24, 16, samples, &o).unwrap();
	for f in &frames {
		encoder.push(f).unwrap();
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
	let none: Vec<RgbaFrame> = Vec::new();
	assert!(matches!(Encoder::new(4, 4, none, &opts(Mode::HalfBlock, 4, 2)), Err(Error::NoFrames)));
}

#[test]
fn encodes_two_tone_image() {
	// Left half red, right half blue, 4x4 pixels -> 4 cols x 2 rows.
	let img = RgbaImage::from_fn(4, 4, |x, _| if x < 2 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
	let bytes = encode(&[frame(img)], &opts(Mode::HalfBlock, 4, 2)).unwrap();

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
		let bytes = encode(&[frame(img)], &opts(mode, 1, 1)).unwrap();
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
	let img =
		RgbaImage::from_fn(2, 2, |x, y| if (x, y) == (1, 1) { image::Rgba([200, 200, 0, 255]) } else { image::Rgba([10, 10, 10, 255]) });
	let bytes = encode(&[frame(img)], &opts(Mode::Quadrant, 1, 1)).unwrap();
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
	let bytes = encode(&[frame(img.clone())], &o).unwrap();
	let (video, dec) = decode_first(&bytes);
	let cell = dec.cell(0, 0);
	assert_eq!(Mode::Braille.glyph_char(cell.glyph), '⡇'); // dots 1, 2, 3, 7
	assert_eq!(video.color(cell.fg), WHITE);
	assert_eq!(video.color(cell.bg), BLACK);

	o.invert = true;
	let bytes = encode(&[frame(img)], &o).unwrap();
	let (_, dec) = decode_first(&bytes);
	assert_eq!(Mode::Braille.glyph_char(dec.cell(0, 0).glyph), '⢸'); // dots 4, 5, 6, 8
}

#[test]
fn ascii_maps_brightness_to_ramp() {
	let img = RgbaImage::from_fn(2, 1, |x, _| if x == 0 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255, 255, 255, 255]) });
	let bytes = encode(&[frame(img)], &opts(Mode::Ascii, 2, 1)).unwrap();
	let (_, dec) = decode_first(&bytes);
	assert_eq!(Mode::Ascii.glyph_char(dec.cell(0, 0).glyph), ' ');
	assert_eq!(Mode::Ascii.glyph_char(dec.cell(1, 0).glyph), '@');
}

#[test]
fn every_mode_produces_a_valid_video() {
	let img = RgbaImage::from_fn(64, 48, |x, y| image::Rgba([(x * 4) as u8, (y * 5) as u8, 128, 255]));
	for mode in Mode::ALL {
		let bytes = encode(&[frame(img.clone()), frame(img.clone())], &opts(mode, 20, 8)).unwrap();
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
	for (f, want) in frames.iter().zip(delays) {
		let got = f.delay_ms();
		assert!((got as i64 - want as i64).abs() <= 10, "{got} vs {want}");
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
		let bytes = encode(&[frame(img.clone())], &opts(mode, 6, 3)).unwrap();
		let video = Video::parse(&bytes).unwrap();
		let mut clip = Clip::from_video(&video).unwrap();
		let before = clip.frames[0].cells.clone();
		let (cols, rows) = (clip.cols, clip.rows);
		// Resizing to the size it already has must not change what is drawn.
		resize(&mut clip, cols, rows, &EncodeOptions::default()).unwrap();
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
		let bytes = encode(&[frame(img.clone()), frame(img.clone())], &opts(mode, 40, 12)).unwrap();
		let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
		let ratio = |c: &Clip| c.cols as f64 / (c.rows as f64 * 2.0);
		let before = ratio(&clip);

		resize(&mut clip, 20, 20, &EncodeOptions::default()).unwrap();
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
	let bytes = encode(&[frame(img)], &opts(Mode::HalfBlock, 4, 2)).unwrap();
	let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
	assert_eq!((clip.cols, clip.rows), (4, 2));
	resize(&mut clip, 8, u16::MAX, &EncodeOptions::default()).unwrap();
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

#[test]
fn an_rgba_frame_checks_its_buffer() {
	assert!(RgbaFrame::new(2, 2, vec![0; 16], 5).is_ok());
	assert!(matches!(RgbaFrame::new(2, 2, vec![0; 15], 5), Err(Error::InvalidOption(_))));
	assert!(RgbaFrame::new(u32::MAX, u32::MAX, Vec::new(), 0).is_err());

	let frame = RgbaFrame::new(1, 1, vec![1, 2, 3, 4], 7).unwrap();
	assert_eq!((frame.width(), frame.height(), frame.delay_ms()), (1, 1, 7));
	assert_eq!(frame.pixels(), [1, 2, 3, 4]);
	assert_eq!(frame.clone().with_delay_ms(9).delay_ms(), 9);
	assert_eq!(frame.into_pixels(), [1, 2, 3, 4]);
}

#[test]
fn an_undecodable_image_is_a_decode_error() {
	let err = source::load_from_reader(std::io::Cursor::new(b"\x89PNG\r\n\x1a\nnot really a png".to_vec())).unwrap_err();
	assert!(matches!(err, source::LoadError::Decode(_)), "{err:?}");
	assert!(std::error::Error::source(&err).is_some());
}

#[test]
fn resize_refuses_a_zero_limit_or_an_empty_clip_and_leaves_the_clip_alone() {
	let img = RgbaImage::from_fn(8, 8, |x, _| if x < 4 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
	let bytes = encode(&[frame(img)], &opts(Mode::HalfBlock, 4, 2)).unwrap();
	let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
	let before = clip.clone();
	for (cols, rows) in [(0, 5), (5, 0), (0, 0)] {
		assert!(matches!(resize(&mut clip, cols, rows, &EncodeOptions::default()), Err(Error::InvalidOption(_))));
		assert_eq!(clip, before);
	}

	let mut empty = Clip::new(Mode::HalfBlock, 0, 0, Vec::new());
	assert!(matches!(resize(&mut empty, 4, 4, &EncodeOptions::default()), Err(Error::InvalidOption(_))));
}
