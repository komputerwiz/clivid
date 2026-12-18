//! clivid: encode and play back video as terminal cells.

#![warn(missing_docs)]

/// Builder methods for the option structs: one `fn name(self, value) -> Self` per field.
/// `set` stores the value as given, `some` wraps it in `Some` for an `Option` field.
macro_rules! setters {
	($($kind:ident $name:ident: $ty:ty),* $(,)?) => {
		$(setters!(@one $kind $name: $ty);)*
	};
	(@one set $name:ident: $ty:ty) => {
		#[doc = concat!("Set `", stringify!($name), "`.")]
		#[must_use]
		pub fn $name(mut self, value: $ty) -> Self {
			self.$name = value;
			self
		}
	};
	(@one some $name:ident: $ty:ty) => {
		#[doc = concat!("Set `", stringify!($name), "`.")]
		#[must_use]
		pub fn $name(mut self, value: $ty) -> Self {
			self.$name = Some(value);
			self
		}
	};
}

// The README's Rust snippets that can compile are checked as doc tests. The ones that need a
// terminal or a file next to the code are marked `rust,ignore`; `examples/ratatui_egg.rs` and the
// doc test in `src/ratatui.rs` cover what they show.
#[cfg(all(doctest, feature = "encode"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

pub mod cell;
pub mod color;
pub mod edit;
pub mod format;
mod octants;
pub mod playback;

#[cfg(feature = "encode")]
pub mod encode;
#[cfg(feature = "term")]
pub mod player;
#[cfg(feature = "ratatui")]
pub mod ratatui;

pub use cell::{Cell, Mode, Rgb};
pub use color::{ColorDepth, Paint, Painter, Styled};
pub use edit::Clip;
pub use format::{Compression, Decoder, Frame, FrameCursor, FrameKind, Header, Video, Writer};
pub use playback::{Playback, PlaybackOptions};

use std::fmt;

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// What can go wrong reading, writing, editing or encoding a video.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
	/// The data does not start with `CVID`.
	BadMagic,
	/// The file has a version byte this reader does not know.
	UnsupportedVersion(u8),
	/// The file uses a render mode this reader does not know.
	UnknownMode(u8),
	/// The data ends in the middle of a structure.
	Truncated,
	/// The data is inconsistent, for example a delta run outside the grid or an unknown flag.
	Corrupt(&'static str),
	/// A palette has more than 256 entries.
	PaletteTooLarge(usize),
	/// The file needs a cargo feature of this crate that is not enabled.
	FeatureDisabled(&'static str),
	/// A frame has a different number of cells than the video's size needs.
	DimensionMismatch {
		/// Cells the size needs.
		expected: usize,
		/// Cells the frame has.
		actual: usize,
	},
	/// Encoding was asked to produce a video from zero frames.
	NoFrames,
	/// An option or edit asked for something that cannot be done, such as cropping outside the video.
	InvalidOption(&'static str),
}

impl fmt::Display for Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Error::BadMagic => write!(f, "not a cvid file (bad magic)"),
			Error::UnsupportedVersion(v) => write!(f, "unsupported cvid version {v}"),
			Error::UnknownMode(m) => write!(f, "unknown render mode {m}"),
			Error::Truncated => write!(f, "unexpected end of data"),
			Error::Corrupt(what) => write!(f, "corrupt data: {what}"),
			Error::PaletteTooLarge(n) => write!(f, "palette has {n} entries (max 256)"),
			Error::FeatureDisabled(feature) => {
				write!(f, "this file needs clivid's `{feature}` feature, which is not enabled")
			}
			Error::DimensionMismatch { expected, actual } => {
				write!(f, "expected {expected} cells, got {actual}")
			}
			Error::NoFrames => write!(f, "no frames to encode"),
			Error::InvalidOption(what) => write!(f, "invalid option: {what}"),
		}
	}
}

impl std::error::Error for Error {}
