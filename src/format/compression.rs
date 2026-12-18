use crate::{Error, Result};

/// The zstd level used when none is given. Level 19 is the strongest that still encodes a
/// long video in reasonable time; files are decoded once, so only the encoder pays for it.
pub const DEFAULT_ZSTD_LEVEL: i32 = 19;

/// How a file's frame data is compressed.
///
/// Reading LZ4 needs clivid's `lz4` feature and reading zstd needs `zstd`. Writing zstd needs
/// `zstd-write`, which also builds the C library. A method whose feature is missing fails with
/// [`Error::FeatureDisabled`] instead of producing a file nobody can read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
	/// The frame data is stored as is. It is used in place from the bytes you give the reader.
	#[default]
	None,
	/// One LZ4 block. Fast to read and write, but it has no entropy coding stage, so noisy
	/// footage barely shrinks.
	Lz4,
	/// One zstd frame. Noticeably smaller than LZ4 on this data and as cheap to read in pure Rust.
	Zstd,
}

impl Compression {
	/// The name used on the command line and in the `include_video!` settings.
	pub fn name(self) -> &'static str {
		match self {
			Compression::None => "none",
			Compression::Lz4 => "lz4",
			Compression::Zstd => "zstd",
		}
	}

	/// The method with this name, as returned by [`name`](Self::name).
	pub fn from_name(name: &str) -> Option<Self> {
		[Compression::None, Compression::Lz4, Compression::Zstd].into_iter().find(|c| c.name() == name)
	}

	/// Check that this build can write the method.
	pub(crate) fn check_write(self) -> Result<()> {
		match self {
			Compression::None => Ok(()),
			Compression::Lz4 if cfg!(feature = "lz4") => Ok(()),
			Compression::Lz4 => Err(Error::FeatureDisabled("lz4")),
			Compression::Zstd if cfg!(feature = "zstd-write") => Ok(()),
			Compression::Zstd => Err(Error::FeatureDisabled("zstd-write")),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn names_round_trip() {
		for c in [Compression::None, Compression::Lz4, Compression::Zstd] {
			assert_eq!(Compression::from_name(c.name()), Some(c));
		}
		assert_eq!(Compression::from_name("gzip"), None);
	}
}
