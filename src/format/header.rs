use crate::{Error, Mode, Result};

pub(crate) const MAGIC: &[u8; 4] = b"CVID";
pub(crate) const VERSION: u8 = 1;
pub(crate) const HEADER_LEN: usize = 21;
/// Each frame starts with `delay_ms` u16, `kind` u8 and `payload_len` u32.
pub(crate) const FRAME_HEADER_LEN: usize = 7;

/// The frame data is `u32` uncompressed length (little endian) followed by one LZ4 block.
pub(crate) const FLAG_LZ4: u8 = 1;
/// Cells are stored as a plane of glyphs, then of foreground colors, then of backgrounds
/// (per frame, or per run in a delta frame) instead of as interleaved triples. Writers set
/// this with compression because the long runs of identical glyph bytes compress well.
pub(crate) const FLAG_PLANAR: u8 = 2;
/// The frame data is `u32` uncompressed length (little endian) followed by one zstd frame.
/// A file never sets this together with [`FLAG_LZ4`].
pub(crate) const FLAG_ZSTD: u8 = 4;
pub(crate) const KNOWN_FLAGS: u8 = FLAG_LZ4 | FLAG_PLANAR | FLAG_ZSTD;

/// The fixed-size start of a file. Read it with [`Video::header`](super::Video::header).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Header {
	/// The render mode.
	pub mode: Mode,
	/// Width in cells.
	pub cols: u16,
	/// Height in cells.
	pub rows: u16,
	/// Number of frames.
	pub frame_count: u32,
	/// Delay of frames that are stored with a delay of 0.
	pub default_delay_ms: u16,
	/// Number of times to play; 0 means forever.
	pub loop_count: u16,
	/// Format flags; see the module docs of [`format`](crate::format). Use
	/// [`Video::compression`](super::Video::compression) rather than reading them.
	pub(crate) flags: u8,
}

impl Header {
	/// Cells in one frame, `cols * rows`.
	pub fn cell_count(&self) -> usize {
		self.cols as usize * self.rows as usize
	}

	pub(crate) fn write(&self, palette_len: u16, out: &mut Vec<u8>) {
		out.extend_from_slice(MAGIC);
		out.push(VERSION);
		out.push(self.mode as u8);
		out.extend_from_slice(&self.cols.to_le_bytes());
		out.extend_from_slice(&self.rows.to_le_bytes());
		out.extend_from_slice(&self.frame_count.to_le_bytes());
		out.extend_from_slice(&self.default_delay_ms.to_le_bytes());
		out.extend_from_slice(&self.loop_count.to_le_bytes());
		out.extend_from_slice(&palette_len.to_le_bytes());
		out.push(self.flags);
	}

	/// Returns the header and the palette length.
	pub(crate) fn read(bytes: &[u8]) -> Result<(Header, u16)> {
		if bytes.len() < HEADER_LEN {
			return Err(Error::Truncated);
		}
		if &bytes[0..4] != MAGIC {
			return Err(Error::BadMagic);
		}
		if bytes[4] != VERSION {
			return Err(Error::UnsupportedVersion(bytes[4]));
		}
		let mode = Mode::from_u8(bytes[5]).ok_or(Error::UnknownMode(bytes[5]))?;
		let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
		let header = Header {
			mode,
			cols: u16_at(6),
			rows: u16_at(8),
			frame_count: u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]),
			default_delay_ms: u16_at(14),
			loop_count: u16_at(16),
			flags: bytes[20],
		};
		Ok((header, u16_at(18)))
	}
}
