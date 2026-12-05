//! Terminal cells and the glyph sets used to draw them.

use crate::octants::OCTANTS;

/// An 8-bit-per-channel color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
	/// Red.
	pub r: u8,
	/// Green.
	pub g: u8,
	/// Blue.
	pub b: u8,
}

impl Rgb {
	/// The color with the given red, green and blue.
	pub const fn new(r: u8, g: u8, b: u8) -> Self {
		Self { r, g, b }
	}
}

/// One terminal cell.
///
/// `glyph` is a bitmask of the sub-pixels that use `fg` (the rest use `bg`),
/// in the bit order given by [`Mode::bit`]. For [`Mode::Ascii`] it is an index
/// into the brightness ramp instead. `fg` and `bg` index the global palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
	/// Sub-pixel mask or ramp index; see the type docs.
	pub glyph: u8,
	/// Palette index of the foreground color.
	pub fg: u8,
	/// Palette index of the background color.
	pub bg: u8,
}

/// How a cell turns sub-pixels into a character. The value of each variant is its byte in
/// the file header. More modes may be added, so match with a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum Mode {
	/// 1x2 sub-pixels using U+2580 and U+2584. Two colors per cell.
	HalfBlock = 0,
	/// 2x2 sub-pixels using U+2596..U+259F. Two colors per cell.
	Quadrant = 1,
	/// 2x4 dots using U+2800..U+28FF. Foreground color only.
	Braille = 2,
	/// 1x1, brightness ramp. Foreground color only.
	Ascii = 3,
	/// 2x3 sub-pixels using U+1FB00..U+1FB3B. Two colors per cell.
	Sextant = 4,
	/// 2x4 sub-pixels using U+1CD00..U+1CDE5 (Unicode 16). Two colors per cell.
	Octant = 5,
}

pub(crate) const ASCII_RAMP: &[u8] = b" .:-=+*#%@";

/// Quadrant glyphs indexed by mask (top-left = 1, top-right = 2, bottom-left = 4, bottom-right = 8).
const QUADRANTS: [char; 16] = [' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█'];

/// Braille dot bit for each `[x][y]` position in a 2x4 cell (Unicode dot numbering).
const BRAILLE_BITS: [[u8; 4]; 2] = [[0, 1, 2, 6], [3, 4, 5, 7]];

/// Sextant glyph for a 2x3 mask (bit = row * 2 + column). The left and right halves
/// already exist in Block Elements, so the sextant range skips them.
fn sextant_char(mask: u8) -> char {
	match mask & 63 {
		0 => ' ',
		21 => '▌',
		42 => '▐',
		63 => '█',
		n => char::from_u32(0x1FB00 + n as u32 - 1 - (n > 21) as u32 - (n > 42) as u32).unwrap(),
	}
}

impl Mode {
	/// Every mode.
	pub const ALL: [Mode; 6] = [Mode::HalfBlock, Mode::Quadrant, Mode::Sextant, Mode::Octant, Mode::Braille, Mode::Ascii];

	/// The name used on the command line and in `include_video!`.
	pub fn name(self) -> &'static str {
		match self {
			Mode::HalfBlock => "half",
			Mode::Quadrant => "quadrant",
			Mode::Sextant => "sextant",
			Mode::Octant => "octant",
			Mode::Braille => "braille",
			Mode::Ascii => "ascii",
		}
	}

	/// The mode stored as `value` in a file header, or `None` if there is no such mode.
	pub fn from_u8(value: u8) -> Option<Self> {
		match value {
			0 => Some(Mode::HalfBlock),
			1 => Some(Mode::Quadrant),
			2 => Some(Mode::Braille),
			3 => Some(Mode::Ascii),
			4 => Some(Mode::Sextant),
			5 => Some(Mode::Octant),
			_ => None,
		}
	}

	/// Whether a cell can show a foreground and a background color (the sub-pixel
	/// modes). Braille and Ascii draw in the foreground color over black.
	pub fn is_two_color(self) -> bool {
		!matches!(self, Mode::Braille | Mode::Ascii)
	}

	/// Sub-pixel grid (width, height) in one cell.
	pub fn pixels_per_cell(self) -> (u32, u32) {
		match self {
			Mode::HalfBlock => (1, 2),
			Mode::Quadrant => (2, 2),
			Mode::Braille => (2, 4),
			Mode::Ascii => (1, 1),
			Mode::Sextant => (2, 3),
			Mode::Octant => (2, 4),
		}
	}

	/// Bit index of the sub-pixel at (`x`, `y`) within a cell's glyph mask.
	pub fn bit(self, x: u32, y: u32) -> u8 {
		match self {
			Mode::HalfBlock => y as u8,
			Mode::Quadrant | Mode::Sextant | Mode::Octant => (y * 2 + x) as u8,
			Mode::Braille => BRAILLE_BITS[x as usize][y as usize],
			Mode::Ascii => 0,
		}
	}

	/// Number of distinct glyph values for this mode.
	pub fn glyph_count(self) -> usize {
		match self {
			Mode::HalfBlock => 4,
			Mode::Quadrant => 16,
			Mode::Braille => 256,
			Mode::Ascii => ASCII_RAMP.len(),
			Mode::Sextant => 64,
			Mode::Octant => 256,
		}
	}

	/// The character to print for a glyph value. Out-of-range values are clamped.
	pub fn glyph_char(self, glyph: u8) -> char {
		match self {
			Mode::HalfBlock => match glyph & 3 {
				0 => ' ',
				1 => '▀',
				2 => '▄',
				_ => '█',
			},
			Mode::Quadrant => QUADRANTS[(glyph & 15) as usize],
			Mode::Braille => char::from_u32(0x2800 + glyph as u32).unwrap(),
			Mode::Sextant => sextant_char(glyph),
			Mode::Octant => OCTANTS[glyph as usize],
			Mode::Ascii => ASCII_RAMP[(glyph as usize).min(ASCII_RAMP.len() - 1)] as char,
		}
	}
}

impl std::str::FromStr for Mode {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, String> {
		Mode::ALL.into_iter().find(|m| m.name() == s).ok_or_else(|| {
			let names: Vec<_> = Mode::ALL.iter().map(|m| m.name()).collect();
			format!("unknown mode '{s}' (expected one of: {})", names.join(", "))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn braille_uses_unicode_dot_numbering() {
		// Dots numbered 1..8 down the left column then right column, with 7 and 8 on the bottom row.
		assert_eq!(Mode::Braille.bit(0, 0), 0);
		assert_eq!(Mode::Braille.bit(1, 0), 3);
		assert_eq!(Mode::Braille.bit(0, 3), 6);
		assert_eq!(Mode::Braille.bit(1, 3), 7);
		assert_eq!(Mode::Braille.glyph_char(0xFF), '⣿');
	}

	#[test]
	fn quadrant_mask_matches_bit_order() {
		let m = Mode::Quadrant;
		let top_left = 1 << m.bit(0, 0);
		let bottom_right = 1 << m.bit(1, 1);
		assert_eq!(m.glyph_char(top_left), '▘');
		assert_eq!(m.glyph_char(bottom_right), '▗');
		assert_eq!(m.glyph_char(top_left | bottom_right), '▚');
	}

	#[test]
	fn mode_round_trips() {
		for m in Mode::ALL {
			assert_eq!(Mode::from_u8(m as u8), Some(m));
		}
		assert_eq!(Mode::from_u8(99), None);
		for m in Mode::ALL {
			assert_eq!(m.name().parse::<Mode>(), Ok(m));
		}
		assert!("hexagon".parse::<Mode>().is_err());
	}

	#[test]
	fn sextant_glyphs() {
		assert_eq!(sextant_char(0), ' ');
		assert_eq!(sextant_char(1), '\u{1FB00}'); // top-left only
		assert_eq!(sextant_char(20), '\u{1FB13}');
		assert_eq!(sextant_char(21), '▌');
		assert_eq!(sextant_char(22), '\u{1FB14}');
		assert_eq!(sextant_char(42), '▐');
		assert_eq!(sextant_char(62), '\u{1FB3B}');
		assert_eq!(sextant_char(63), '█');
	}

	#[test]
	fn every_glyph_is_distinct() {
		for m in Mode::ALL {
			if m == Mode::Ascii {
				continue;
			}
			let mut seen = std::collections::HashSet::new();
			for g in 0..m.glyph_count() {
				assert!(seen.insert(m.glyph_char(g as u8)), "{m:?} glyph {g} duplicates another");
			}
		}
	}

	#[test]
	fn octants_agree_with_quadrants_and_braille_layout() {
		let o = Mode::Octant;
		let q = Mode::Quadrant;
		// A quadrant mask expands to the octant cells it covers.
		for mask in 0u8..16 {
			let mut pattern = 0u8;
			for (qbit, cells) in [(0, [(0, 0), (0, 1)]), (1, [(1, 0), (1, 1)]), (2, [(0, 2), (0, 3)]), (3, [(1, 2), (1, 3)])] {
				if mask >> qbit & 1 == 1 {
					for (x, y) in cells {
						pattern |= 1 << o.bit(x, y);
					}
				}
			}
			assert_eq!(o.glyph_char(pattern), q.glyph_char(mask), "quadrant mask {mask}");
		}
		assert_eq!(o.glyph_char(0x04), '\u{1CD00}'); // OCTANT-3: middle-left cell only
	}
}
