#![cfg(feature = "encode")]

use clivid::edit::WriteOptions;
use clivid::encode::{self, EncodeOptions, RgbaFrame};
use clivid::{Clip, Compression, Mode, Video};
use image::{Rgba, RgbaImage};
use std::time::Duration;

/// Six 48x48 frames with a bar moving across a gradient, 100 ms each.
fn source() -> Vec<RgbaFrame> {
	(0..6u32)
		.map(|n| {
			let img = RgbaImage::from_fn(48, 48, |x, y| {
				if x / 8 == n { Rgba([255, 255, 255, 255]) } else { Rgba([(x * 5) as u8, (y * 5) as u8, 60, 255]) }
			});
			RgbaFrame::new(48, 48, img.into_raw(), 100).unwrap()
		})
		.collect()
}

/// The compression methods the `encode` feature can write.
fn methods() -> Vec<Compression> {
	let mut methods = vec![Compression::None];
	if cfg!(feature = "lz4") {
		methods.push(Compression::Lz4);
	}
	if cfg!(feature = "zstd-write") {
		methods.push(Compression::Zstd);
	}
	methods
}

fn encoded(mode: Mode, compression: Compression) -> Vec<u8> {
	let opts = EncodeOptions::default().mode(mode).max_cols(24).max_rows(12).compression(compression);
	encode::encode(&source(), &opts).unwrap()
}

fn assert_valid(bytes: &[u8], mode: Mode) -> Clip {
	let video = Video::parse(bytes).unwrap();
	assert_eq!(video.header().mode, mode);
	let clip = Clip::from_video(&video).unwrap();
	for cell in clip.frames.iter().flat_map(|f| &f.cells) {
		assert!((cell.glyph as usize) < mode.glyph_count(), "{mode:?}");
		assert!((cell.fg as usize) < clip.palette.len() && (cell.bg as usize) < clip.palette.len(), "{mode:?}");
	}
	clip
}

#[test]
fn every_edit_yields_a_valid_file_in_every_mode() {
	for mode in Mode::ALL {
		for compression in methods() {
			let bytes = encoded(mode, compression);
			let mut clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
			assert_eq!(clip.duration(), Duration::from_millis(600));

			clip.trim_time(Duration::from_millis(100), Some(Duration::from_millis(500))).unwrap();
			assert_eq!(clip.frames.len(), 4);
			clip.speed(2.0).unwrap();
			assert_eq!(clip.duration(), Duration::from_millis(200));
			clip.limit_fps(10.0).unwrap();
			assert_eq!(clip.duration(), Duration::from_millis(200));
			clip.crop(2, 1, 10, 5).unwrap();
			encode::resize(&mut clip, 6, 6, &EncodeOptions::default()).unwrap();
			clip.loop_count = 2;

			let out = clip.to_bytes(&WriteOptions::default().keyframe_interval(2).compression(compression)).unwrap();
			let back = assert_valid(&out, mode);
			assert_eq!(back, {
				let mut expected = clip.clone();
				expected.compact_palette();
				expected
			});
			assert_eq!(back.loop_count, 2, "{mode:?}");
			assert!(back.cols <= 6 && back.rows <= 6, "{mode:?}");
		}
	}
}

#[test]
fn unedited_clip_survives_a_rewrite() {
	// Rewriting drops unused palette entries, so compare what the cells look like.
	type Look = (u8, clivid::Rgb, clivid::Rgb);
	fn looks(clip: &Clip) -> Vec<(u32, Vec<Look>)> {
		let shown = |f: &clivid::edit::ClipFrame| {
			f.cells.iter().map(|c| (c.glyph, clip.palette[c.fg as usize], clip.palette[c.bg as usize])).collect()
		};
		clip.frames.iter().map(|f| (f.delay_ms, shown(f))).collect()
	}

	for compression in methods() {
		let bytes = encoded(Mode::Octant, compression);
		let clip = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
		let again = clip.to_bytes(&WriteOptions::default().compression(compression)).unwrap();
		let back = Clip::from_video(&Video::parse(&again).unwrap()).unwrap();
		assert_eq!(looks(&back), looks(&clip));
	}
}
