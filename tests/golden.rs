//! Golden `.cvid` files. They are committed under `tests/golden/` and must keep parsing to
//! the cells that `scene` and `long_skip` describe. The expectations are computed by plain
//! functions here, never by reading the files back through the writer, so a change to the
//! reader or to the format shows up as a failure.
//!
//! The files are written by `cargo test --test golden --all-features -- --ignored regenerate`.
//! Run that only when the format changes on purpose; a changed file is a format break.

use clivid::{Cell, FrameKind, Mode, Rgb, Video, Writer};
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

fn write_scene(mode: Mode, lz4: bool) -> Vec<u8> {
	let mut w = Writer::new(mode, COLS, ROWS, palette(), DEFAULT_DELAY).unwrap().keyframe_interval(KEY_INTERVAL).loop_count(LOOPS);
	#[cfg(feature = "lz4")]
	{
		w = w.lz4(lz4);
	}
	#[cfg(not(feature = "lz4"))]
	assert!(!lz4);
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

fn write_long_skip(lz4: bool) -> Vec<u8> {
	let mut w = Writer::new(Mode::HalfBlock, LONG_COLS, LONG_ROWS, palette(), 40).unwrap();
	#[cfg(feature = "lz4")]
	{
		w = w.lz4(lz4);
	}
	#[cfg(not(feature = "lz4"))]
	assert!(!lz4);
	for (cells, delay) in long_skip().iter().zip(LONG_DELAYS) {
		w.push_frame(cells, delay).unwrap();
	}
	w.finish()
}

fn name(mode: Mode, lz4: bool) -> String {
	format!("{}-{}.cvid", mode.name(), if lz4 { "lz4" } else { "plain" })
}

fn long_name(lz4: bool) -> String {
	format!("long-skip-{}.cvid", if lz4 { "lz4" } else { "plain" })
}

/// What a golden file is expected to hold.
struct Expect<'a> {
	mode: Mode,
	cols: u16,
	rows: u16,
	lz4: bool,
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
	assert_eq!(video.is_compressed(), want.lz4);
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

fn check_scene(mode: Mode, lz4: bool) {
	let bytes = std::fs::read(dir().join(name(mode, lz4))).unwrap();
	let cells = scene(mode);
	let want = Expect {
		mode,
		cols: COLS,
		rows: ROWS,
		lz4,
		default_delay: DEFAULT_DELAY,
		loops: LOOPS,
		delays: &DELAYS,
		kinds: &KINDS,
		cells: &cells,
	};
	check(&bytes, &want);
	// The writer still produces the file byte for byte. This may change on purpose, but
	// then the files need regenerating and the change is a format change.
	assert_eq!(bytes, write_scene(mode, lz4), "{} no longer matches the writer", name(mode, lz4));
}

fn check_long_skip(lz4: bool) {
	let bytes = std::fs::read(dir().join(long_name(lz4))).unwrap();
	let kinds = [FrameKind::Key, FrameKind::Delta, FrameKind::Delta];
	let cells = long_skip();
	let want = Expect {
		mode: Mode::HalfBlock,
		cols: LONG_COLS,
		rows: LONG_ROWS,
		lz4,
		default_delay: 40,
		loops: 0,
		delays: &LONG_DELAYS,
		kinds: &kinds,
		cells: &cells,
	};
	check(&bytes, &want);
	assert_eq!(bytes, write_long_skip(lz4), "{} no longer matches the writer", long_name(lz4));
}

#[test]
fn plain_files_parse_to_known_cells() {
	for mode in Mode::ALL {
		check_scene(mode, false);
	}
	check_long_skip(false);
}

#[test]
#[cfg(feature = "lz4")]
fn lz4_files_parse_to_known_cells() {
	for mode in Mode::ALL {
		check_scene(mode, true);
	}
	check_long_skip(true);
}

/// The scene and the long skip really cover what the files are meant to cover.
#[test]
fn scenes_exercise_the_format() {
	let plain = write_scene(Mode::HalfBlock, false);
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
	for mode in Mode::ALL {
		std::fs::write(dir().join(name(mode, false)), write_scene(mode, false)).unwrap();
		#[cfg(feature = "lz4")]
		std::fs::write(dir().join(name(mode, true)), write_scene(mode, true)).unwrap();
	}
	std::fs::write(dir().join(long_name(false)), write_long_skip(false)).unwrap();
	#[cfg(feature = "lz4")]
	std::fs::write(dir().join(long_name(true)), write_long_skip(true)).unwrap();
}

/// Two promises the format description makes about what a reader does with extras.
#[test]
fn readers_ignore_trailing_bytes_and_reject_unknown_flags() {
	let mut bytes = write_scene(Mode::HalfBlock, false);
	let want = scene(Mode::HalfBlock);
	bytes.extend_from_slice(b"trailing garbage");
	let video = Video::parse(&bytes).unwrap();
	let mut decoder = video.decoder();
	for frame in video.frames() {
		decoder.apply(&frame.unwrap()).unwrap();
	}
	assert_eq!(decoder.cells(), want.last().unwrap().as_slice());

	let mut flagged = write_scene(Mode::HalfBlock, false);
	flagged[20] |= 0x80;
	assert!(Video::parse(&flagged).is_err());
}
