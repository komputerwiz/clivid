use super::CELL_BYTES;
use super::Compression;
use super::header::{FLAG_LZ4, FLAG_PLANAR, FLAG_ZSTD, FRAME_HEADER_LEN, HEADER_LEN, Header, KNOWN_FLAGS};
use crate::{Cell, Error, Result, Rgb};
use std::borrow::Cow;

/// A parsed `.cvid` file. Uncompressed files are used in place, borrowing their bytes
/// (suitable for `include_bytes!`); compressed files are decompressed once at parse time.
#[derive(Clone, Debug)]
pub struct Video<'a> {
	header: Header,
	palette: &'a [u8],
	frames: Cow<'a, [u8]>,
	/// Bytes the frame data takes in the file.
	stored_len: usize,
}

/// Whether a frame stands alone or changes the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameKind {
	/// Holds every cell.
	Key,
	/// Holds only the cells that changed.
	Delta,
}

/// One frame of a file, not yet applied to a grid. Pass it to [`Decoder::apply`].
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
	/// How long to show this frame; the default delay is already applied.
	pub delay_ms: u16,
	/// Key or delta.
	pub kind: FrameKind,
	planar: bool,
	payload: &'a [u8],
}

impl<'a> Video<'a> {
	/// Read the header and palette, and decompress the frame data if the file needs it.
	///
	/// The frames themselves are checked as they are read.
	pub fn parse(bytes: &'a [u8]) -> Result<Self> {
		let (header, palette_len) = Header::read(bytes)?;
		if palette_len > 256 {
			return Err(Error::PaletteTooLarge(palette_len as usize));
		}
		let palette_end = HEADER_LEN + palette_len as usize * 3;
		if bytes.len() < palette_end {
			return Err(Error::Truncated);
		}
		if header.flags & !KNOWN_FLAGS != 0 {
			return Err(Error::Corrupt("unknown flags"));
		}
		if header.flags & FLAG_LZ4 != 0 && header.flags & FLAG_ZSTD != 0 {
			return Err(Error::Corrupt("conflicting compression flags"));
		}
		let data = &bytes[palette_end..];
		let compression = compression_of(header.flags);
		let frames =
			if compression == Compression::None { Cow::Borrowed(data) } else { Cow::Owned(decompress(compression, data, &header)?) };
		Ok(Video { header, palette: &bytes[HEADER_LEN..palette_end], frames, stored_len: data.len() })
	}

	/// Whether the file stores its frames compressed, with any method.
	pub fn is_compressed(&self) -> bool {
		self.compression() != Compression::None
	}

	/// How the file stores its frame data.
	pub fn compression(&self) -> Compression {
		compression_of(self.header.flags)
	}

	/// Size in bytes of the frame data as the file stores it. For a compressed file that is the
	/// length prefix and the compressed data; see [`frame_data_len`](Self::frame_data_len) for the
	/// size after decompressing.
	pub fn stored_frame_data_len(&self) -> usize {
		self.stored_len
	}

	/// Size in bytes of the frame data once decompressed.
	pub fn frame_data_len(&self) -> usize {
		self.frames.len()
	}

	/// The file header.
	pub fn header(&self) -> &Header {
		&self.header
	}

	/// Number of palette entries.
	pub fn palette_len(&self) -> usize {
		self.palette.len() / 3
	}

	/// Palette color for an index. Out-of-range indices yield black.
	pub fn color(&self, index: u8) -> Rgb {
		match self.palette.get(index as usize * 3..index as usize * 3 + 3) {
			Some(c) => Rgb::new(c[0], c[1], c[2]),
			None => Rgb::default(),
		}
	}

	/// The palette colors in index order.
	pub fn palette(&self) -> impl Iterator<Item = Rgb> + 'a {
		let bytes = self.palette;
		(0..bytes.len() / 3).map(move |i| Rgb::new(bytes[3 * i], bytes[3 * i + 1], bytes[3 * i + 2]))
	}

	/// Iterate over the frames from the first. Each is a [`Result`], since the data is only
	/// checked as it is read.
	pub fn frames(&self) -> Frames<'_> {
		self.frames_from(FrameCursor { offset: 0, remaining: self.header.frame_count })
	}

	/// Resume iteration at a position saved with [`Frames::cursor`].
	pub fn frames_from(&self, cursor: FrameCursor) -> Frames<'_> {
		Frames {
			rest: &self.frames[cursor.offset.min(self.frames.len())..],
			total: self.frames.len(),
			planar: self.header.flags & FLAG_PLANAR != 0,
			remaining: cursor.remaining,
			default_delay_ms: self.header.default_delay_ms,
		}
	}

	/// A decoder for this video, with an all-default grid.
	pub fn decoder(&self) -> Decoder {
		Decoder::new(&self.header)
	}
}

fn compression_of(flags: u8) -> Compression {
	if flags & FLAG_LZ4 != 0 {
		Compression::Lz4
	} else if flags & FLAG_ZSTD != 0 {
		Compression::Zstd
	} else {
		Compression::None
	}
}

/// Split the length prefix off compressed frame data and check that the length is plausible.
#[cfg(any(feature = "lz4", feature = "zstd"))]
fn uncompressed_len<'a>(data: &'a [u8], header: &Header) -> Result<(usize, &'a [u8])> {
	let Some((len, rest)) = data.split_first_chunk::<4>() else {
		return Err(Error::Truncated);
	};
	let len = u32::from_le_bytes(*len) as usize;
	// No frame can be bigger than a key frame with every cell as its own delta run
	// (4 bytes of run header per 3-byte cell) plus the frame header, so a
	// larger claimed size is corrupt. This stops a tiny file requesting a huge buffer.
	let per_frame = FRAME_HEADER_LEN + header.cell_count() * (CELL_BYTES + 4);
	if len > per_frame.saturating_mul(header.frame_count as usize) {
		return Err(Error::Corrupt("implausible uncompressed size"));
	}
	Ok((len, rest))
}

fn decompress(compression: Compression, data: &[u8], header: &Header) -> Result<Vec<u8>> {
	match compression {
		Compression::Lz4 => decompress_lz4(data, header),
		Compression::Zstd => decompress_zstd(data, header),
		Compression::None => Ok(data.to_vec()),
	}
}

#[cfg(feature = "lz4")]
fn decompress_lz4(data: &[u8], header: &Header) -> Result<Vec<u8>> {
	let (len, block) = uncompressed_len(data, header)?;
	let out = lz4_flex::block::decompress(block, len).map_err(|_| Error::Corrupt("invalid lz4 data"))?;
	if out.len() != len {
		return Err(Error::Corrupt("lz4 data has the wrong length"));
	}
	Ok(out)
}

#[cfg(not(feature = "lz4"))]
fn decompress_lz4(_data: &[u8], _header: &Header) -> Result<Vec<u8>> {
	Err(Error::FeatureDisabled("lz4"))
}

#[cfg(feature = "zstd")]
fn decompress_zstd(data: &[u8], header: &Header) -> Result<Vec<u8>> {
	use std::io::Read;

	let (len, frame) = uncompressed_len(data, header)?;
	let mut decoder = ruzstd::decoding::StreamingDecoder::new(frame).map_err(|_| Error::Corrupt("invalid zstd data"))?;
	// The claimed length is only checked against what the header allows, which can be large for
	// a tiny file, so cap what is reserved up front and let the buffer grow with real data.
	let mut out = Vec::with_capacity(len.min(frame.len().saturating_mul(16)));
	// Read one byte more than claimed, so data that is longer than it says is caught as well.
	decoder.by_ref().take(len as u64 + 1).read_to_end(&mut out).map_err(|_| Error::Corrupt("invalid zstd data"))?;
	if out.len() != len {
		return Err(Error::Corrupt("zstd data has the wrong length"));
	}
	Ok(out)
}

#[cfg(not(feature = "zstd"))]
fn decompress_zstd(_data: &[u8], _header: &Header) -> Result<Vec<u8>> {
	Err(Error::FeatureDisabled("zstd"))
}

/// A saved position in a video's frame list. It holds no borrow, so it can live in
/// long-lived state; use it only with the video it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCursor {
	offset: usize,
	remaining: u32,
}

/// An iterator over a video's frames; see [`Video::frames`].
pub struct Frames<'a> {
	rest: &'a [u8],
	total: usize,
	planar: bool,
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
			if self.rest.len() < FRAME_HEADER_LEN {
				return Err(Error::Truncated);
			}
			let (head, body) = self.rest.split_at(FRAME_HEADER_LEN);
			let delay = u16::from_le_bytes([head[0], head[1]]);
			let kind = match head[2] {
				0 => FrameKind::Key,
				1 => FrameKind::Delta,
				_ => return Err(Error::Corrupt("unknown frame kind")),
			};
			let len = u32::from_le_bytes([head[3], head[4], head[5], head[6]]) as usize;
			if body.len() < len {
				return Err(Error::Truncated);
			}
			self.rest = &body[len..];
			Ok(Frame { delay_ms: if delay == 0 { self.default_delay_ms } else { delay }, kind, planar: self.planar, payload: &body[..len] })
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
/// The cell grid of a video at some frame; apply frames to it in order.
pub struct Decoder {
	cols: usize,
	rows: usize,
	cells: Vec<Cell>,
}

impl Decoder {
	/// A decoder with an all-default grid of the header's size.
	pub fn new(header: &Header) -> Self {
		Decoder { cols: header.cols as usize, rows: header.rows as usize, cells: vec![Cell::default(); header.cell_count()] }
	}

	/// Width in cells.
	pub fn cols(&self) -> usize {
		self.cols
	}

	/// Height in cells.
	pub fn rows(&self) -> usize {
		self.rows
	}

	/// Row-major cells of the most recently applied frame.
	pub fn cells(&self) -> &[Cell] {
		&self.cells
	}

	/// The cell at a column and row.
	pub fn cell(&self, col: usize, row: usize) -> Cell {
		self.cells[row * self.cols + col]
	}

	/// Apply a frame, calling `changed(index)` for each cell whose value differs from before.
	///
	/// The grid starts out as all-default cells, so a consumer drawing the first frame
	/// should treat everything as changed rather than rely on the callback.
	pub fn apply_with(&mut self, frame: &Frame<'_>, mut changed: impl FnMut(usize)) -> Result<()> {
		let total = self.cells.len();
		// `cells` holds `count` cells, either as interleaved triples or as three planes.
		let planar = frame.planar;
		let read_cell = |cells: &[u8], count: usize, k: usize| {
			if planar {
				Cell { glyph: cells[k], fg: cells[count + k], bg: cells[2 * count + k] }
			} else {
				Cell { glyph: cells[3 * k], fg: cells[3 * k + 1], bg: cells[3 * k + 2] }
			}
		};

		match frame.kind {
			FrameKind::Key => {
				if frame.payload.len() != total * CELL_BYTES {
					return Err(Error::DimensionMismatch { expected: total, actual: frame.payload.len() / CELL_BYTES });
				}
				for (i, slot) in self.cells.iter_mut().enumerate() {
					let cell = read_cell(frame.payload, total, i);
					if *slot != cell {
						*slot = cell;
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
					for k in 0..count {
						let cell = read_cell(&p[..bytes], count, k);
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

	/// Replace the whole grid with `cells` (which must have the same size), calling
	/// `changed(index)` for each cell whose value differs from before.
	pub(crate) fn restore(&mut self, cells: &[Cell], mut changed: impl FnMut(usize)) {
		debug_assert_eq!(cells.len(), self.cells.len());
		for (i, (slot, cell)) in self.cells.iter_mut().zip(cells).enumerate() {
			if slot != cell {
				*slot = *cell;
				changed(i);
			}
		}
	}

	/// Apply a frame to the grid.
	pub fn apply(&mut self, frame: &Frame<'_>) -> Result<()> {
		self.apply_with(frame, |_| {})
	}
}
