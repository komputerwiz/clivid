use crate::{Error, Result};
use std::fmt;
use std::str::FromStr;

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
	/// Every method, in the order of the format's flags.
	pub const ALL: [Compression; 3] = [Compression::None, Compression::Lz4, Compression::Zstd];

	/// The name used on the command line and in the `include_video!` settings.
	pub fn name(self) -> &'static str {
		match self {
			Compression::None => "none",
			Compression::Lz4 => "lz4",
			Compression::Zstd => "zstd",
		}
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

impl fmt::Display for Compression {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.name())
	}
}

impl FromStr for Compression {
	type Err = String;

	fn from_str(s: &str) -> std::result::Result<Self, String> {
		Compression::ALL.into_iter().find(|c| c.name() == s).ok_or_else(|| {
			let names: Vec<_> = Compression::ALL.iter().map(|c| c.name()).collect();
			format!("unknown compression '{s}' (expected one of: {})", names.join(", "))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn names_round_trip() {
		for c in Compression::ALL {
			assert_eq!(c.to_string().parse::<Compression>(), Ok(c));
		}
		let err = "gzip".parse::<Compression>().unwrap_err();
		assert!(err.contains("unknown compression 'gzip'") && err.contains("none, lz4, zstd"), "{err}");
	}
}
