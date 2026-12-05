#![cfg(feature = "lz4")]

use clivid::{Cell, Error, Mode, Rgb, Video, Writer};

/// Deterministic pseudo-random cells, changing a fraction of them each frame.
fn frames(cols: usize, rows: usize, count: usize) -> Vec<Vec<Cell>> {
	let mut state = 0x1234_5678_u32;
	let mut next = move || {
		state = state.wrapping_mul(1664525).wrapping_add(1013904223);
		(state >> 16) as u8
	};
	let mut grid: Vec<Cell> = (0..cols * rows).map(|_| Cell { glyph: next() % 4, fg: next() % 8, bg: next() % 8 }).collect();
	let mut out = Vec::new();
	for _ in 0..count {
		for cell in grid.iter_mut() {
			if next() % 5 == 0 {
				*cell = Cell { glyph: next() % 4, fg: next() % 8, bg: next() % 8 };
			}
		}
		out.push(grid.clone());
	}
	out
}

fn palette() -> Vec<Rgb> {
	(0..8).map(|i| Rgb::new(i * 30, 255 - i * 30, i * 10)).collect()
}

fn encode(lz4: bool, frames: &[Vec<Cell>], cols: u16, rows: u16) -> Vec<u8> {
	let mut w = Writer::new(Mode::Quadrant, cols, rows, palette(), 40).unwrap().keyframe_interval(7).lz4(lz4);
	for (i, f) in frames.iter().enumerate() {
		w.push_frame(f, if i % 3 == 0 { 25 } else { 0 }).unwrap();
	}
	w.finish()
}

#[test]
fn compressed_files_decode_to_the_same_cells() {
	let (cols, rows) = (13, 9);
	let all = frames(cols as usize, rows as usize, 30);
	let plain = encode(false, &all, cols, rows);
	let packed = encode(true, &all, cols, rows);

	let (a, b) = (Video::parse(&plain).unwrap(), Video::parse(&packed).unwrap());
	assert!(!a.is_compressed() && b.is_compressed());
	assert_eq!(b.header().frame_count, 30);
	assert!(b.frame_data_len() > 0);
	// What the file stores is everything after the 21-byte header and the 8-color palette.
	assert_eq!(a.stored_frame_data_len(), a.frame_data_len());
	assert_eq!(b.stored_frame_data_len(), packed.len() - 21 - 8 * 3);
	assert!(b.stored_frame_data_len() < b.frame_data_len());

	let (mut da, mut db) = (a.decoder(), b.decoder());
	for (i, (fa, fb)) in a.frames().zip(b.frames()).enumerate() {
		let (fa, fb) = (fa.unwrap(), fb.unwrap());
		assert_eq!((fa.kind, fa.delay_ms), (fb.kind, fb.delay_ms), "frame {i}");
		da.apply(&fa).unwrap();
		db.apply(&fb).unwrap();
		assert_eq!(da.cells(), all[i].as_slice(), "plain, frame {i}");
		assert_eq!(db.cells(), all[i].as_slice(), "compressed, frame {i}");
	}
}

#[test]
fn compression_shrinks_repetitive_content() {
	let cells = vec![Cell { glyph: 1, fg: 2, bg: 3 }; 40 * 20];
	let mut plain = Writer::new(Mode::HalfBlock, 40, 20, palette(), 40).unwrap();
	let mut packed = Writer::new(Mode::HalfBlock, 40, 20, palette(), 40).unwrap().lz4(true);
	plain.push_frame(&cells, 0).unwrap();
	packed.push_frame(&cells, 0).unwrap();
	let (plain, packed) = (plain.finish(), packed.finish());
	assert!(packed.len() * 4 < plain.len(), "{} vs {}", packed.len(), plain.len());
}

#[test]
fn corrupt_compressed_data_is_rejected() {
	let all = frames(6, 4, 5);
	let good = encode(true, &all, 6, 4);
	let header_and_palette = 21 + 8 * 3;

	// Truncated block.
	assert!(Video::parse(&good[..good.len() - 3]).is_err());

	// A tiny file claiming a huge uncompressed size must not allocate it.
	let mut huge = good[..header_and_palette].to_vec();
	huge.extend_from_slice(&u32::MAX.to_le_bytes());
	huge.extend_from_slice(&[0x00]);
	assert_eq!(Video::parse(&huge).unwrap_err(), Error::Corrupt("implausible uncompressed size"));

	// Garbage that does not decode, and no room for the length field at all.
	let mut garbage = good[..header_and_palette].to_vec();
	garbage.extend_from_slice(&40u32.to_le_bytes());
	garbage.extend_from_slice(&[0xFF; 16]);
	assert!(Video::parse(&garbage).is_err());
	assert_eq!(Video::parse(&good[..header_and_palette + 2]).unwrap_err(), Error::Truncated);

	// Flags this version does not know.
	let mut flagged = good.clone();
	flagged[20] |= 0x80;
	assert_eq!(Video::parse(&flagged).unwrap_err(), Error::Corrupt("unknown flags"));
}

#[test]
fn compressed_playback_works() {
	use clivid::Playback;
	use std::time::Duration;

	let all = frames(5, 3, 6);
	let bytes = encode(true, &all, 5, 3);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	assert_eq!(p.decoder().cells(), all[0].as_slice());
	p.tick(&video, Duration::from_millis(25)).unwrap();
	assert_eq!(p.frame_index(), 1);
	assert_eq!(p.decoder().cells(), all[1].as_slice());
}
