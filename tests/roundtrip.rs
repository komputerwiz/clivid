use clivid::{Cell, Compression, FrameKind, Mode, Rgb, Video, Writer};

fn grid(cols: usize, rows: usize, f: impl Fn(usize) -> Cell) -> Vec<Cell> {
	(0..cols * rows).map(f).collect()
}

fn palette() -> Vec<Rgb> {
	vec![Rgb::new(0, 0, 0), Rgb::new(255, 0, 0), Rgb::new(0, 255, 0), Rgb::new(0, 0, 255)]
}

#[test]
fn key_and_delta_round_trip() {
	let (cols, rows) = (7usize, 5usize);
	let a = grid(cols, rows, |i| Cell { glyph: (i % 4) as u8, fg: 1, bg: 0 });
	let mut b = a.clone();
	b[3].fg = 2;
	b[4].bg = 3; // adjacent run
	b[20].glyph = 3; // separate run
	b[22].glyph = 1; // one-cell gap from the previous run: merged
	let c = grid(cols, rows, |i| Cell { glyph: 0, fg: 3, bg: (i % 3) as u8 }); // everything changes

	let mut w = Writer::new(Mode::HalfBlock, cols as u16, rows as u16, palette(), 40).unwrap();
	for (cells, delay) in [(&a, 0), (&b, 25), (&c, 0)] {
		w.push_frame(cells, delay).unwrap();
	}
	let bytes = w.finish();

	let video = Video::parse(&bytes).unwrap();
	assert_eq!(video.header().frame_count, 3);
	assert_eq!(video.palette_len(), 4);
	assert_eq!(video.color(1), Rgb::new(255, 0, 0));

	let frames: Vec<_> = video.frames().collect::<Result<_, _>>().unwrap();
	assert_eq!(frames.len(), 3);
	assert_eq!(frames[0].kind, FrameKind::Key);
	assert_eq!(frames[1].kind, FrameKind::Delta);
	assert_eq!(frames[2].kind, FrameKind::Key); // delta would not be smaller
	assert_eq!(frames.iter().map(|f| f.delay_ms).collect::<Vec<_>>(), [40, 25, 40]);

	let mut dec = video.decoder();
	for (frame, expected) in frames.iter().zip([&a, &b, &c]) {
		dec.apply(frame).unwrap();
		assert_eq!(dec.cells(), expected.as_slice());
	}
}

#[test]
fn delta_reports_only_changed_cells() {
	let a = grid(4, 4, |_| Cell::default());
	let mut b = a.clone();
	b[5].glyph = 1;

	let mut w = Writer::new(Mode::Quadrant, 4, 4, palette(), 40).unwrap();
	w.push_frame(&a, 0).unwrap();
	w.push_frame(&b, 0).unwrap();
	let bytes = w.finish();

	let video = Video::parse(&bytes).unwrap();
	let mut dec = video.decoder();
	let mut frames = video.frames();
	dec.apply(&frames.next().unwrap().unwrap()).unwrap();
	let mut touched = Vec::new();
	dec.apply_with(&frames.next().unwrap().unwrap(), |i| touched.push(i)).unwrap();
	assert_eq!(touched, [5]);
}

#[test]
fn periodic_keyframes() {
	let a = grid(3, 3, |_| Cell::default());
	let mut b = a.clone();
	b[0].glyph = 1;

	let mut w = Writer::new(Mode::Ascii, 3, 3, palette(), 40).unwrap().keyframe_interval(2);
	for _ in 0..4 {
		w.push_frame(&a, 0).unwrap();
		w.push_frame(&b, 0).unwrap();
	}
	let bytes = w.finish();
	let kinds: Vec<_> = Video::parse(&bytes).unwrap().frames().map(|f| f.unwrap().kind).collect();
	assert_eq!(kinds[0], FrameKind::Key);
	assert_eq!(kinds[1], FrameKind::Delta);
	assert_eq!(kinds[2], FrameKind::Key);
	assert_eq!(kinds[4], FrameKind::Key);
}

#[test]
fn rejects_bad_input() {
	assert!(Video::parse(b"nope").is_err());
	assert!(Video::parse(&[0u8; 64]).is_err());

	let a = grid(2, 2, |_| Cell::default());
	let mut w = Writer::new(Mode::HalfBlock, 2, 2, palette(), 40).unwrap();
	w.push_frame(&a, 0).unwrap();
	assert!(w.push_frame(&a[..3], 0).is_err());
	let mut bytes = w.finish();
	bytes.truncate(bytes.len() - 2);
	let video = Video::parse(&bytes).unwrap();
	assert!(video.frames().next().unwrap().is_err());
}

/// Without the `lz4` feature a compressed file is refused with a clear error.
#[cfg(not(feature = "lz4"))]
#[test]
fn compressed_files_need_the_lz4_feature() {
	let mut w = Writer::new(Mode::HalfBlock, 2, 2, palette(), 40).unwrap();
	w.push_frame(&grid(2, 2, |_| Cell::default()), 0).unwrap();
	let mut bytes = w.finish();
	bytes[20] |= 1; // header flags: LZ4
	assert_eq!(Video::parse(&bytes).unwrap_err(), clivid::Error::FeatureDisabled("lz4"));
}

/// Without the `zstd` feature a zstd file is refused with a clear error.
#[cfg(not(feature = "zstd"))]
#[test]
fn zstd_files_need_the_zstd_feature() {
	let mut w = Writer::new(Mode::HalfBlock, 2, 2, palette(), 40).unwrap();
	w.push_frame(&grid(2, 2, |_| Cell::default()), 0).unwrap();
	let mut bytes = w.finish();
	bytes[20] |= 4; // header flags: zstd
	assert_eq!(Video::parse(&bytes).unwrap_err(), clivid::Error::FeatureDisabled("zstd"));
}

/// A writer refuses a method this build cannot write instead of producing a file nobody can read.
#[test]
fn writer_refuses_methods_whose_feature_is_off() {
	let writer = || Writer::new(Mode::HalfBlock, 2, 2, palette(), 40).unwrap();
	assert!(writer().compression(Compression::None).is_ok());
	assert_eq!(writer().compression(Compression::Lz4).is_ok(), cfg!(feature = "lz4"));
	assert_eq!(writer().compression(Compression::Zstd).is_ok(), cfg!(feature = "zstd-write"));
	if !cfg!(feature = "zstd-write") {
		assert!(matches!(writer().compression(Compression::Zstd), Err(clivid::Error::FeatureDisabled("zstd-write"))));
	}
}

/// A gap of unchanged cells longer than a u16 can express must not wrap around.
#[test]
fn delta_skips_longer_than_u16() {
	let (cols, rows) = (300usize, 300usize);
	let a = grid(cols, rows, |_| Cell::default());
	let mut b = a.clone();
	b[cols * rows - 1].glyph = 1;
	let mut c = b.clone();
	c[0].fg = 2;
	c[cols * rows - 1].bg = 3;

	let build = |compression: Compression| {
		let mut w = Writer::new(Mode::HalfBlock, cols as u16, rows as u16, palette(), 40).unwrap().compression(compression).unwrap();
		for cells in [&a, &b, &c] {
			w.push_frame(cells, 0).unwrap();
		}
		w.finish()
	};

	let mut variants = vec![Compression::None];
	if cfg!(feature = "lz4") {
		variants.push(Compression::Lz4);
	}
	if cfg!(feature = "zstd-write") {
		variants.push(Compression::Zstd);
	}
	for compression in variants {
		let bytes = build(compression);
		let video = Video::parse(&bytes).unwrap();
		let frames: Vec<_> = video.frames().collect::<Result<_, _>>().unwrap();
		assert_eq!(frames[1].kind, FrameKind::Delta);
		assert_eq!(frames[2].kind, FrameKind::Delta);
		let mut dec = video.decoder();
		for (frame, expected) in frames.iter().zip([&a, &b, &c]) {
			dec.apply(frame).unwrap();
			assert_eq!(dec.cells(), expected.as_slice(), "{compression:?}");
		}
	}
}
