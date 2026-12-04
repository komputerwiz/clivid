//! clivid: encode and play back video as terminal cells.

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
pub use format::{Decoder, Frame, FrameCursor, FrameKind, Header, Video, Writer};
pub use playback::{Playback, PlaybackOptions};

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
	BadMagic,
	UnsupportedVersion(u8),
	UnknownMode(u8),
	Truncated,
	Corrupt(&'static str),
	PaletteTooLarge(usize),
	/// The file needs a cargo feature of this crate that is not enabled.
	FeatureDisabled(&'static str),
	DimensionMismatch {
		expected: usize,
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
