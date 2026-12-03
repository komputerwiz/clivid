use super::CELL_BYTES;
use super::header::Header;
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
}

impl Writer {
	pub fn new(
		mode: Mode,
		cols: u16,
		rows: u16,
		palette: Vec<Rgb>,
		default_delay_ms: u16,
	) -> Result<Self> {
		if palette.len() > 256 {
			return Err(Error::PaletteTooLarge(palette.len()));
		}
		Ok(Writer {
			header: Header {
				mode,
				cols,
				rows,
				frame_count: 0,
				default_delay_ms,
				loop_count: 0,
				flags: 0,
			},
			palette,
			keyframe_interval: 60,
			since_key: 0,
			prev: Vec::new(),
			frames: Vec::new(),
		})
	}

	pub fn keyframe_interval(mut self, frames: u32) -> Self {
		self.keyframe_interval = frames.max(1);
		self
	}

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

	pub fn finish(self) -> Vec<u8> {
		let mut out = Vec::with_capacity(21 + self.palette.len() * 3 + self.frames.len());
		self.header.write(self.palette.len() as u16, &mut out);
		for c in &self.palette {
			out.extend_from_slice(&[c.r, c.g, c.b]);
		}
		out.extend_from_slice(&self.frames);
		out
	}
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

		out.extend_from_slice(&((start - pos) as u16).to_le_bytes());
		out.extend_from_slice(&((end - start) as u16).to_le_bytes());
		for c in &next[start..end] {
			out.extend_from_slice(&[c.glyph, c.fg, c.bg]);
		}
		pos = end;
		i = end;
	}
	out
}
