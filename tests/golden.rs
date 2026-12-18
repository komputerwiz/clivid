//! Golden `.cvid` files. They are committed under `tests/golden/` and must keep parsing to
//! the cells that `scene` and `long_skip` describe. The expectations are computed by plain
//! functions here, never by reading the files back through the writer, so a change to the
//! reader or to the format shows up as a failure.
//!
//! The files are written by `cargo test --test golden --all-features -- --ignored regenerate`.
//! Run that only when the format changes on purpose; a changed file is a format break.
//!
//! The writer must reproduce the plain and LZ4 files byte for byte. A zstd file is only checked by
//! the cells it decodes to, because libzstd's output can change between its versions without the
//! format changing.

use clivid::{Cell, Compression, FrameKind, Mode, Rgb, Video, Writer};
use std::path::PathBuf;

const COLS: u16 = 6;
const ROWS: u16 = 4;
const DEFAULT_DELAY: u16 = 50;
const LOOPS: u16 = 3;
/// Delays as written; 0 means "use the default".
const DELAYS: [u16; 5] = [30, 0, 70, 0, 120];
const KEY_INTERVAL: u32 = 3;
const KINDS: [FrameKind; 5] = [FrameKind::Key, FrameKind::Delta, FrameKind::Delta, FrameKind::Key, FrameKind::Delta];

fn dir() -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

fn palette() -> Vec<Rgb> {
	(0..8u8).map(|i| Rgb::new(i * 30, 255 - i * 30, i * 10 + 5)).collect()
}

/// Glyphs below this keep the top bit clear, as the encoder's fit does.
fn glyph_limit(mode: Mode) -> usize {
	if mode == Mode::Ascii { mode.glyph_count() } else { mode.glyph_count() / 2 }
}

/// Frame `n` of the scene: a pattern of every cell, with `n` shifting a few of them.
fn scene(mode: Mode) -> Vec<Vec<Cell>> {
	let limit = glyph_limit(mode);
	let mut grid: Vec<Cell> = (0..COLS as usize * ROWS as usize)
		.map(|i| Cell { glyph: ((i * 7 + 1) % limit) as u8, fg: (i % 8) as u8, bg: ((i * 3 + 1) % 8) as u8 })
		.collect();
	let mut frames = vec![grid.clone()];
	// Frames 1, 2 and 4 change two cells each; frame 3 is a forced key frame and changes one.
	for (n, changed) in [[3usize, 11], [5, 20], [0, 0], [8, 17]].into_iter().enumerate() {
		for (k, &i) in changed.iter().enumerate() {
			if n == 2 && k == 1 {
				continue;
			}
			grid[i] = Cell { glyph: ((i * 5 + n + 2) % limit) as u8, fg: ((i + n + 1) % 8) as u8, bg: ((i + 2 * n + 3) % 8) as u8 };
		}
		frames.push(grid.clone());
	}
	frames
}

fn write_scene(mode: Mode, compression: Compression) -> Vec<u8> {
	let mut w = Writer::new(mode, COLS, ROWS, palette(), DEFAULT_DELAY)
		.unwrap()
		.keyframe_interval(KEY_INTERVAL)
		.loop_count(LOOPS)
		.compression(compression)
		.unwrap();
	for (cells, delay) in scene(mode).iter().zip(DELAYS) {
		w.push_frame(cells, delay).unwrap();
	}
	w.finish()
}

const LONG_COLS: u16 = 300;
const LONG_ROWS: u16 = 240;
const LONG_DELAYS: [u16; 3] = [10, 0, 25];

/// 72000 cells. Frame 1 changes the first and last cell, which are further apart than a
/// delta run's 16-bit skip can reach, so the file needs a run with a count of zero.
fn long_skip() -> Vec<Vec<Cell>> {
	let base = Cell { glyph: 1, fg: 1, bg: 0 };
	let mut grid = vec![base; LONG_COLS as usize * LONG_ROWS as usize];
	let mut frames = vec![grid.clone()];
	let last = grid.len() - 1;
	grid[0] = Cell { glyph: 2, fg: 2, bg: 1 };
	grid[last] = Cell { glyph: 3, fg: 3, bg: 2 };
	frames.push(grid.clone());
	grid[0] = base;
	frames.push(grid.clone());
	frames
}

fn write_long_skip(compression: Compression) -> Vec<u8> {
	let mut w = Writer::new(Mode::HalfBlock, LONG_COLS, LONG_ROWS, palette(), 40).unwrap().compression(compression).unwrap();
	for (cells, delay) in long_skip().iter().zip(LONG_DELAYS) {
		w.push_frame(cells, delay).unwrap();
	}
	w.finish()
}

fn suffix(compression: Compression) -> &'static str {
	match compression {
		Compression::None => "plain",
		other => other.name(),
	}
}

fn name(mode: Mode, compression: Compression) -> String {
	format!("{}-{}.cvid", mode.name(), suffix(compression))
}

fn long_name(compression: Compression) -> String {
	format!("long-skip-{}.cvid", suffix(compression))
}

/// What a golden file is expected to hold.
struct Expect<'a> {
	mode: Mode,
	cols: u16,
	rows: u16,
	compression: Compression,
	default_delay: u16,
	loops: u16,
	delays: &'a [u16],
	kinds: &'a [FrameKind],
	cells: &'a [Vec<Cell>],
}

fn check(bytes: &[u8], want: &Expect) {
	let video = Video::parse(bytes).unwrap();
	let h = video.header();
	assert_eq!((h.mode, h.cols, h.rows), (want.mode, want.cols, want.rows));
	assert_eq!((h.frame_count as usize, h.default_delay_ms, h.loop_count), (want.cells.len(), want.default_delay, want.loops));
	assert_eq!(video.compression(), want.compression);
	assert_eq!(video.palette().collect::<Vec<_>>(), palette());

	let mut decoder = video.decoder();
	let mut seen = 0;
	for (i, frame) in video.frames().enumerate() {
		let frame = frame.unwrap();
		let want_delay = if want.delays[i] == 0 { want.default_delay } else { want.delays[i] };
		assert_eq!(frame.delay_ms, want_delay, "delay of frame {i}");
		assert_eq!(frame.kind, want.kinds[i], "kind of frame {i}");
		decoder.apply(&frame).unwrap();
		assert_eq!(decoder.cells(), want.cells[i].as_slice(), "cells of frame {i}");
		seen += 1;
	}
	assert_eq!(seen, want.cells.len());
}

/// Whether this build can write the method, so that the writer can be compared with the file.
fn can_write(compression: Compression) -> bool {
	compression == Compression::None
		|| (compression == Compression::Lz4 && cfg!(feature = "lz4"))
		|| (compression == Compression::Zstd && cfg!(feature = "zstd-write"))
}

fn check_scene(mode: Mode, compression: Compression) {
	let bytes = std::fs::read(dir().join(name(mode, compression))).unwrap();
	let cells = scene(mode);
	let want = Expect {
		mode,
		cols: COLS,
		rows: ROWS,
		compression,
		default_delay: DEFAULT_DELAY,
		loops: LOOPS,
		delays: &DELAYS,
		kinds: &KINDS,
		cells: &cells,
	};
	check(&bytes, &want);
	if !can_write(compression) {
		return;
	}
	let written = write_scene(mode, compression);
	if compression == Compression::Zstd {
		// The bytes depend on the libzstd version; what they decode to must not.
		check(&written, &want);
	} else {
		// The writer still produces the file byte for byte. This may change on purpose, but
		// then the files need regenerating and the change is a format change.
		assert_eq!(bytes, written, "{} no longer matches the writer", name(mode, compression));
	}
}

fn check_long_skip(compression: Compression) {
	let bytes = std::fs::read(dir().join(long_name(compression))).unwrap();
	let kinds = [FrameKind::Key, FrameKind::Delta, FrameKind::Delta];
	let cells = long_skip();
	let want = Expect {
		mode: Mode::HalfBlock,
		cols: LONG_COLS,
		rows: LONG_ROWS,
		compression,
		default_delay: 40,
		loops: 0,
		delays: &LONG_DELAYS,
		kinds: &kinds,
		cells: &cells,
	};
	check(&bytes, &want);
	if !can_write(compression) {
		return;
	}
	let written = write_long_skip(compression);
	if compression == Compression::Zstd {
		check(&written, &want);
	} else {
		assert_eq!(bytes, written, "{} no longer matches the writer", long_name(compression));
	}
}

#[test]
fn plain_files_parse_to_known_cells() {
	for mode in Mode::ALL {
		check_scene(mode, Compression::None);
	}
	check_long_skip(Compression::None);
}

#[test]
#[cfg(feature = "lz4")]
fn lz4_files_parse_to_known_cells() {
	for mode in Mode::ALL {
		check_scene(mode, Compression::Lz4);
	}
	check_long_skip(Compression::Lz4);
}

#[test]
#[cfg(feature = "zstd")]
fn zstd_files_parse_to_known_cells() {
	for mode in Mode::ALL {
		check_scene(mode, Compression::Zstd);
	}
	check_long_skip(Compression::Zstd);
}

/// The scene and the long skip really cover what the files are meant to cover.
#[test]
fn scenes_exercise_the_format() {
	let plain = write_scene(Mode::HalfBlock, Compression::None);
	let video = Video::parse(&plain).unwrap();
	let kinds: Vec<_> = video.frames().map(|f| f.unwrap().kind).collect();
	assert_eq!(kinds, KINDS);
	assert!(DELAYS.contains(&0));
	let long = long_skip();
	assert!(long[0].len() - 1 > u16::MAX as usize);
}

#[test]
#[ignore = "rewrites the golden files; run by hand when the format changes on purpose"]
fn regenerate() {
	std::fs::create_dir_all(dir()).unwrap();
	for compression in [Compression::None, Compression::Lz4, Compression::Zstd] {
		if !can_write(compression) {
			continue;
		}
		for mode in Mode::ALL {
			std::fs::write(dir().join(name(mode, compression)), write_scene(mode, compression)).unwrap();
		}
		std::fs::write(dir().join(long_name(compression)), write_long_skip(compression)).unwrap();
	}
}

/// Two promises the format description makes about what a reader does with extras.
#[test]
fn readers_ignore_trailing_bytes_and_reject_unknown_flags() {
	let mut bytes = write_scene(Mode::HalfBlock, Compression::None);
	let want = scene(Mode::HalfBlock);
	bytes.extend_from_slice(b"trailing garbage");
	let video = Video::parse(&bytes).unwrap();
	let mut decoder = video.decoder();
	for frame in video.frames() {
		decoder.apply(&frame.unwrap()).unwrap();
	}
	assert_eq!(decoder.cells(), want.last().unwrap().as_slice());

	let mut flagged = write_scene(Mode::HalfBlock, Compression::None);
	flagged[20] |= 0x80;
	assert!(Video::parse(&flagged).is_err());
}
