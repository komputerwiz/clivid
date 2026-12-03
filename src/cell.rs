//! Terminal cells and the glyph sets used to draw them.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
	pub r: u8,
	pub g: u8,
	pub b: u8,
}

impl Rgb {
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
	pub glyph: u8,
	pub fg: u8,
	pub bg: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Mode {
	/// 1x2 sub-pixels using U+2580 and U+2584. Two colours per cell.
	HalfBlock = 0,
	/// 2x2 sub-pixels using U+2596..U+259F. Two colours per cell.
	Quadrant = 1,
	/// 2x4 dots using U+2800..U+28FF. Foreground colour only.
	Braille = 2,
	/// 1x1, brightness ramp. Foreground colour only.
	Ascii = 3,
}

const ASCII_RAMP: &[u8] = b" .:-=+*#%@";

/// Quadrant glyphs indexed by mask (top-left = 1, top-right = 2, bottom-left = 4, bottom-right = 8).
const QUADRANTS: [char; 16] = [
	' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
];

/// Braille dot bit for each `[x][y]` position in a 2x4 cell (Unicode dot numbering).
const BRAILLE_BITS: [[u8; 4]; 2] = [[0, 1, 2, 6], [3, 4, 5, 7]];

impl Mode {
	pub fn from_u8(value: u8) -> Option<Self> {
		match value {
			0 => Some(Mode::HalfBlock),
			1 => Some(Mode::Quadrant),
			2 => Some(Mode::Braille),
			3 => Some(Mode::Ascii),
			_ => None,
		}
	}

	/// Sub-pixel grid (width, height) in one cell.
	pub fn pixels_per_cell(self) -> (u32, u32) {
		match self {
			Mode::HalfBlock => (1, 2),
			Mode::Quadrant => (2, 2),
			Mode::Braille => (2, 4),
			Mode::Ascii => (1, 1),
		}
	}

	/// Bit index of the sub-pixel at (`x`, `y`) within a cell's glyph mask.
	pub fn bit(self, x: u32, y: u32) -> u8 {
		match self {
			Mode::HalfBlock => y as u8,
			Mode::Quadrant => (y * 2 + x) as u8,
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
			Mode::Ascii => ASCII_RAMP[(glyph as usize).min(ASCII_RAMP.len() - 1)] as char,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn braille_matches_braille_art_layout() {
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
		for m in [Mode::HalfBlock, Mode::Quadrant, Mode::Braille, Mode::Ascii] {
			assert_eq!(Mode::from_u8(m as u8), Some(m));
		}
		assert_eq!(Mode::from_u8(99), None);
	}
}
