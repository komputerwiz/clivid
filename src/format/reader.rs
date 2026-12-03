use super::CELL_BYTES;
use super::header::{HEADER_LEN, Header};
use crate::{Cell, Error, Result, Rgb};

/// A parsed `.cvid` file borrowing its bytes (suitable for `include_bytes!`).
#[derive(Clone, Copy, Debug)]
pub struct Video<'a> {
	header: Header,
	palette: &'a [u8],
	frames: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
	Key,
	Delta,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
	/// How long to show this frame; the default delay is already applied.
	pub delay_ms: u16,
	pub kind: FrameKind,
	payload: &'a [u8],
}

impl<'a> Video<'a> {
	pub fn parse(bytes: &'a [u8]) -> Result<Self> {
		let (header, palette_len) = Header::read(bytes)?;
		if palette_len > 256 {
			return Err(Error::PaletteTooLarge(palette_len as usize));
		}
		let palette_end = HEADER_LEN + palette_len as usize * 3;
		if bytes.len() < palette_end {
			return Err(Error::Truncated);
		}
		Ok(Video {
			header,
			palette: &bytes[HEADER_LEN..palette_end],
			frames: &bytes[palette_end..],
		})
	}

	pub fn header(&self) -> &Header {
		&self.header
	}

	pub fn palette_len(&self) -> usize {
		self.palette.len() / 3
	}

	/// Palette colour for an index. Out-of-range indices yield black.
	pub fn color(&self, index: u8) -> Rgb {
		match self.palette.get(index as usize * 3..index as usize * 3 + 3) {
			Some(c) => Rgb::new(c[0], c[1], c[2]),
			None => Rgb::default(),
		}
	}

	pub fn palette(&self) -> impl Iterator<Item = Rgb> + 'a {
		self.palette.chunks_exact(3).map(|c| Rgb::new(c[0], c[1], c[2]))
	}

	pub fn frames(&self) -> Frames<'a> {
		Frames {
			rest: self.frames,
			total: self.frames.len(),
			remaining: self.header.frame_count,
			default_delay_ms: self.header.default_delay_ms,
		}
	}

	/// Resume iteration at a position saved with [`Frames::cursor`].
	pub fn frames_from(&self, cursor: FrameCursor) -> Frames<'a> {
		Frames {
			rest: &self.frames[cursor.offset.min(self.frames.len())..],
			total: self.frames.len(),
			remaining: cursor.remaining,
			default_delay_ms: self.header.default_delay_ms,
		}
	}

	pub fn decoder(&self) -> Decoder {
		Decoder::new(&self.header)
	}
}

/// A saved position in a video's frame list. It holds no borrow, so it can live in
/// long-lived state; use it only with the video it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCursor {
	offset: usize,
	remaining: u32,
}

pub struct Frames<'a> {
	rest: &'a [u8],
	total: usize,
	remaining: u32,
	default_delay_ms: u16,
}

impl Frames<'_> {
	/// Where this iterator will continue from.
	pub fn cursor(&self) -> FrameCursor {
		FrameCursor { offset: self.total - self.rest.len(), remaining: self.remaining }
	}
}

impl<'a> Iterator for Frames<'a> {
	type Item = Result<Frame<'a>>;

	fn next(&mut self) -> Option<Self::Item> {
		if self.remaining == 0 {
			return None;
		}
		self.remaining -= 1;

		let item = (|| {
			if self.rest.len() < 7 {
				return Err(Error::Truncated);
			}
			let delay = u16::from_le_bytes([self.rest[0], self.rest[1]]);
			let kind = match self.rest[2] {
				0 => FrameKind::Key,
				1 => FrameKind::Delta,
				_ => return Err(Error::Corrupt("unknown frame kind")),
			};
			let len = u32::from_le_bytes([self.rest[3], self.rest[4], self.rest[5], self.rest[6]]) as usize;
			let body = &self.rest[7..];
			if body.len() < len {
				return Err(Error::Truncated);
			}
			self.rest = &body[len..];
			Ok(Frame {
				delay_ms: if delay == 0 { self.default_delay_ms } else { delay },
				kind,
				payload: &body[..len],
			})
		})();

		if item.is_err() {
			// Stop after the first error so callers don't loop on garbage.
			self.remaining = 0;
		}
		Some(item)
	}
}

/// Holds the current cell grid and applies frames to it in order.
#[derive(Clone, Debug)]
pub struct Decoder {
	cols: usize,
	rows: usize,
	cells: Vec<Cell>,
}

impl Decoder {
	pub fn new(header: &Header) -> Self {
		Decoder {
			cols: header.cols as usize,
			rows: header.rows as usize,
			cells: vec![Cell::default(); header.cell_count()],
		}
	}

	pub fn cols(&self) -> usize {
		self.cols
	}

	pub fn rows(&self) -> usize {
		self.rows
	}

	/// Row-major cells of the most recently applied frame.
	pub fn cells(&self) -> &[Cell] {
		&self.cells
	}

	pub fn cell(&self, col: usize, row: usize) -> Cell {
		self.cells[row * self.cols + col]
	}

	/// Apply a frame, calling `changed(index)` for each cell whose value differs from before.
	///
	/// The grid starts out as all-default cells, so a consumer drawing the first frame
	/// should treat everything as changed rather than rely on the callback.
	pub fn apply_with(&mut self, frame: &Frame<'_>, mut changed: impl FnMut(usize)) -> Result<()> {
		let total = self.cells.len();
		let read_cell = |b: &[u8]| Cell { glyph: b[0], fg: b[1], bg: b[2] };

		match frame.kind {
			FrameKind::Key => {
				if frame.payload.len() != total * CELL_BYTES {
					return Err(Error::DimensionMismatch {
						expected: total,
						actual: frame.payload.len() / CELL_BYTES,
					});
				}
				for (i, b) in frame.payload.chunks_exact(CELL_BYTES).enumerate() {
					let cell = read_cell(b);
					if self.cells[i] != cell {
						self.cells[i] = cell;
						changed(i);
					}
				}
			}
			FrameKind::Delta => {
				let mut p = frame.payload;
				let mut pos = 0usize;
				while !p.is_empty() {
					if p.len() < 4 {
						return Err(Error::Truncated);
					}
					let skip = u16::from_le_bytes([p[0], p[1]]) as usize;
					let count = u16::from_le_bytes([p[2], p[3]]) as usize;
					p = &p[4..];
					let bytes = count * CELL_BYTES;
					if p.len() < bytes {
						return Err(Error::Truncated);
					}
					pos += skip;
					if pos + count > total {
						return Err(Error::Corrupt("delta run out of bounds"));
					}
					for (k, b) in p[..bytes].chunks_exact(CELL_BYTES).enumerate() {
						let cell = read_cell(b);
						if self.cells[pos + k] != cell {
							self.cells[pos + k] = cell;
							changed(pos + k);
						}
					}
					pos += count;
					p = &p[bytes..];
				}
			}
		}
		Ok(())
	}

	pub fn apply(&mut self, frame: &Frame<'_>) -> Result<()> {
		self.apply_with(frame, |_| {})
	}
}
