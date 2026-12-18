use super::CELL_BYTES;
use super::header::{FLAG_LZ4, FLAG_PLANAR, FLAG_ZSTD, HEADER_LEN, Header};
use super::{Compression, DEFAULT_ZSTD_LEVEL};
use crate::{Cell, Error, Mode, Result, Rgb};

/// Builds a `.cvid` file in memory. Frames after the first are stored as deltas
/// against the previous frame, with a key frame every `keyframe_interval` frames.
pub struct Writer {
	header: Header,
	palette: Vec<Rgb>,
	keyframe_interval: u32,
	since_key: u32,
	prev: Vec<Cell>,
	frames: Vec<u8>,
	compression: Compression,
	zstd_level: i32,
}

impl Writer {
	/// Start a file of the given size. The palette has at most 256 entries and every frame's cells
	/// index into it.
	pub fn new(mode: Mode, cols: u16, rows: u16, palette: Vec<Rgb>, default_delay_ms: u16) -> Result<Self> {
		if palette.len() > 256 {
			return Err(Error::PaletteTooLarge(palette.len()));
		}
		Ok(Writer {
			header: Header { mode, cols, rows, frame_count: 0, default_delay_ms, loop_count: 0, flags: 0 },
			palette,
			keyframe_interval: 60,
			since_key: 0,
			prev: Vec::new(),
			frames: Vec::new(),
			compression: Compression::None,
			zstd_level: DEFAULT_ZSTD_LEVEL,
		})
	}

	/// Frames between forced key frames (at least 1; the default is 60).
	pub fn keyframe_interval(mut self, frames: u32) -> Self {
		self.keyframe_interval = frames.max(1);
		self
	}

	/// Compress the frame data. Reading such a file needs the matching feature (`lz4` or `zstd`).
	///
	/// This also stores cells as separate glyph, foreground and background planes, which
	/// compress much better than interleaved cells. Call it before `push_frame`. It fails with
	/// [`Error::FeatureDisabled`] when this build cannot write the method: LZ4 needs `lz4` and
	/// zstd needs `zstd-write`.
	pub fn compression(mut self, compression: Compression) -> Result<Self> {
		compression.check_write()?;
		self.compression = compression;
		Ok(self)
	}

	/// The zstd level, 1 to 22 (the default is [`DEFAULT_ZSTD_LEVEL`]). Other values are clamped.
	/// It only matters with [`Compression::Zstd`].
	pub fn zstd_level(mut self, level: i32) -> Self {
		self.zstd_level = level.clamp(1, 22);
		self
	}

	/// Times to play, stored in the header as a default; 0 means forever.
	pub fn loop_count(mut self, loops: u16) -> Self {
		self.header.loop_count = loops;
		self
	}

	/// Append a frame. `delay_ms` of 0 means "use the default delay".
	pub fn push_frame(&mut self, cells: &[Cell], delay_ms: u16) -> Result<()> {
		let expected = self.header.cell_count();
		if cells.len() != expected {
			return Err(Error::DimensionMismatch { expected, actual: cells.len() });
		}

		let key_payload_len = expected * CELL_BYTES;
		let delta = if self.prev.is_empty() || self.since_key >= self.keyframe_interval {
			None
		} else {
			let d = encode_delta(&self.prev, cells);
			(d.len() < key_payload_len).then_some(d)
		};

		let (kind, payload) = match delta {
			Some(d) => (1u8, d),
			None => {
				let mut k = Vec::with_capacity(key_payload_len);
				for c in cells {
					k.extend_from_slice(&[c.glyph, c.fg, c.bg]);
				}
				(0u8, k)
			}
		};

		let payload = if self.compression != Compression::None { to_planar(kind, &payload) } else { payload };
		self.since_key = if kind == 0 { 1 } else { self.since_key + 1 };
		self.frames.extend_from_slice(&delay_ms.to_le_bytes());
		self.frames.push(kind);
		self.frames.extend_from_slice(&(payload.len() as u32).to_le_bytes());
		self.frames.extend_from_slice(&payload);
		self.header.frame_count += 1;
		self.prev.clear();
		self.prev.extend_from_slice(cells);
		Ok(())
	}

	/// Finish the file and return its bytes.
	pub fn finish(self) -> Vec<u8> {
		let Writer { mut header, palette, frames, compression, zstd_level, .. } = self;
		let frames = match compression {
			Compression::None => frames,
			Compression::Lz4 => {
				header.flags |= FLAG_LZ4 | FLAG_PLANAR;
				compress_lz4(&frames)
			}
			Compression::Zstd => {
				header.flags |= FLAG_ZSTD | FLAG_PLANAR;
				compress_zstd(&frames, zstd_level)
			}
		};

		let mut out = Vec::with_capacity(HEADER_LEN + palette.len() * 3 + frames.len());
		header.write(palette.len() as u16, &mut out);
		for c in &palette {
			out.extend_from_slice(&[c.r, c.g, c.b]);
		}
		out.extend_from_slice(&frames);
		out
	}
}

/// The frame data as the file stores it with LZ4: its length, then one block.
#[cfg(feature = "lz4")]
fn compress_lz4(frames: &[u8]) -> Vec<u8> {
	let mut region = length_prefix(frames);
	region.extend_from_slice(&lz4_flex::block::compress(frames));
	region
}

/// Only `Writer::compression` turns compression on, and it checks the feature first.
#[cfg(not(feature = "lz4"))]
fn compress_lz4(_frames: &[u8]) -> Vec<u8> {
	unreachable!("Writer::compression refuses LZ4 without the `lz4` feature")
}

/// The frame data as the file stores it with zstd: its length, then one frame.
#[cfg(feature = "zstd-write")]
fn compress_zstd(frames: &[u8], level: i32) -> Vec<u8> {
	let mut region = length_prefix(frames);
	region.extend_from_slice(&zstd::bulk::compress(frames, level).expect("zstd compression of an in-memory buffer"));
	region
}

#[cfg(not(feature = "zstd-write"))]
fn compress_zstd(_frames: &[u8], _level: i32) -> Vec<u8> {
	unreachable!("Writer::compression refuses zstd without the `zstd-write` feature")
}

#[cfg(any(feature = "lz4", feature = "zstd-write"))]
fn length_prefix(frames: &[u8]) -> Vec<u8> {
	let len = u32::try_from(frames.len()).expect("frame data larger than 4 GiB");
	len.to_le_bytes().to_vec()
}

/// Regroup a frame payload from interleaved cells into glyph, foreground and background planes.
fn to_planar(kind: u8, payload: &[u8]) -> Vec<u8> {
	fn planes(cells: &[u8]) -> Vec<u8> {
		let mut out = Vec::with_capacity(cells.len());
		for field in 0..CELL_BYTES {
			out.extend(cells.iter().skip(field).step_by(CELL_BYTES));
		}
		out
	}

	if kind == 0 {
		return planes(payload);
	}
	let mut out = Vec::with_capacity(payload.len());
	let mut p = payload;
	while !p.is_empty() {
		let count = u16::from_le_bytes([p[2], p[3]]) as usize;
		let end = 4 + count * CELL_BYTES;
		out.extend_from_slice(&p[..4]);
		out.extend_from_slice(&planes(&p[4..end]));
		p = &p[end..];
	}
	out
}

/// Encode changed cells as runs. A gap of one unchanged cell is cheaper to include
/// (3 bytes) than to split on (4-byte run header), so such gaps are merged.
fn encode_delta(prev: &[Cell], next: &[Cell]) -> Vec<u8> {
	const MAX_RUN: usize = u16::MAX as usize;
	let mut out = Vec::new();
	let mut pos = 0usize; // end of the last emitted run
	let mut i = 0usize;

	while i < next.len() {
		if prev[i] == next[i] {
			i += 1;
			continue;
		}

		let start = i;
		let mut end = i + 1; // exclusive end of the run
		let mut j = end;
		while j < next.len() && end - start < MAX_RUN {
			if prev[j] != next[j] {
				j += 1;
				end = j;
			} else if j + 1 < next.len() && prev[j + 1] != next[j + 1] {
				// single-cell gap followed by another change: merge across it
				j += 1;
			} else {
				break;
			}
		}
		let end = end.min(start + MAX_RUN);

		// A gap longer than a u16 can hold is covered by empty runs that only skip.
		let mut gap = start - pos;
		while gap > MAX_RUN {
			out.extend_from_slice(&u16::MAX.to_le_bytes());
			out.extend_from_slice(&0u16.to_le_bytes());
			gap -= MAX_RUN;
		}
		out.extend_from_slice(&(gap as u16).to_le_bytes());
		out.extend_from_slice(&((end - start) as u16).to_le_bytes());
		for c in &next[start..end] {
			out.extend_from_slice(&[c.glyph, c.fg, c.bg]);
		}
		pos = end;
		i = end;
	}
	out
}
