//! The `.cvid` container.
//!
//! ```text
//! Header (21 bytes, little endian):
//!   magic "CVID", version u8, mode u8, cols u16, rows u16, frame_count u32,
//!   default_delay_ms u16, loop_count u16 (0 = forever), palette_len u16, flags u8
//! Palette: palette_len x (r, g, b), at most 256 entries
//! Frame data: the frames below, or with flag bit 0 (LZ4) a u32 uncompressed length
//!   followed by the frames as a single LZ4 block
//! Frames, each: delay_ms u16 (0 = default), kind u8 (0 key, 1 delta), payload_len u32, payload
//!   key payload:   cols*rows cells
//!   delta payload: repeated (skip u16, count u16, count cells)
//! Cell: glyph u8, fg u8, bg u8
//! ```

mod header;
mod reader;
mod writer;

pub use header::Header;
pub use reader::{Decoder, Frame, FrameCursor, FrameKind, Frames, Video};
pub use writer::Writer;

pub(crate) const CELL_BYTES: usize = 3;
