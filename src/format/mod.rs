//! The `.cvid` container.
//!
//! All integers are little endian.
//!
//! ```text
//! Header (21 bytes):
//!   magic "CVID", version u8 (1), mode u8, cols u16, rows u16, frame_count u32,
//!   default_delay_ms u16, loop_count u16 (0 = forever), palette_len u16, flags u8
//!   mode:  0 half, 1 quadrant, 2 braille, 3 ascii, 4 sextant, 5 octant
//!   flags: bit 0 = frame data is LZ4 compressed, bit 1 = cells are stored as planes,
//!          bit 2 = frame data is zstd compressed (never together with bit 0)
//! Palette: palette_len x (r, g, b), at most 256 entries
//! Frame data: the frames below, or with flag bit 0 (LZ4) a u32 uncompressed length
//!   followed by the frames as a single LZ4 block, or with flag bit 2 (zstd) a u32
//!   uncompressed length followed by the frames as a single zstd frame
//! Frames, each: delay_ms u16 (0 = default), kind u8 (0 key, 1 delta), payload_len u32, payload
//!   key payload:   cols*rows cells, row by row
//!   delta payload: repeated (skip u16, count u16, count cells)
//! Cell: glyph u8, fg u8, bg u8 (palette indices)
//! ```
//!
//! # Meaning
//!
//! - `glyph` is a bitmask of the sub-pixels drawn in the foreground color, in the bit order
//!   of [`Mode::bit`](crate::Mode::bit). For `ascii` it is an index into the ramp
//!   ` .:-=+*#%@` instead, and out-of-range values are clamped to the last entry. A palette
//!   index past the end of the palette reads as black.
//! - `delay_ms` of 0 means `default_delay_ms`. Players treat a delay under 1 ms as 1 ms.
//! - A delta run's `skip` counts unchanged cells since the end of the previous run (or the
//!   start of the grid), so runs only move forward and must stay inside the grid. A run with
//!   `count` 0 only skips, which is how a gap longer than 65535 cells is covered; readers
//!   must accept it.
//! - With flag bit 1, the `n` cells of a key frame, or of each delta run, are stored as `n`
//!   glyphs, then `n` foreground indices, then `n` background indices. Writers set it with
//!   any compression because planes compress far better than interleaved cells. Each flag
//!   stands alone in the reader, except that bits 0 and 2 together are corrupt.
//! - The first frame is a key frame (`Writer` guarantees it; seeking rejects a file where it
//!   is not). Later key frames are the writer's choice. Bytes after the last frame are
//!   ignored.
//!
//! # Compatibility
//!
//! A reader must keep reading every file an earlier release wrote, and the committed files
//! in `tests/golden/` check this. A change to the format is made in one of three ways:
//!
//! - A new header flag, for an optional feature a reader could not guess. The reader rejects
//!   flags it does not know, so a flag is only ever set when the file needs it, and it is
//!   added to `KNOWN_FLAGS` in the same change. Old readers then fail cleanly with a corrupt
//!   file error instead of misreading.
//! - A new mode value, which is the same case: older readers fail with `UnknownMode`.
//! - A new version byte, only for a change of layout that old readers cannot safely skip. The
//!   reader for version 1 stays, so old files keep working.
//!
//! The version byte is 1 and stays 1 until a layout change needs it.

mod compression;
mod header;
mod reader;
mod writer;

pub use compression::{Compression, DEFAULT_ZSTD_LEVEL};
pub use header::Header;
pub use reader::{Decoder, Frame, FrameCursor, FrameKind, Frames, Video};
pub use writer::Writer;

pub(crate) const CELL_BYTES: usize = 3;
