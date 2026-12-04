//! Glyph table for the 256 patterns of a 2x4 cell, computed at compile time.
//!
//! Bit i of the pattern is octant cell i+1, numbered row-major:
//!
//! ```text
//! 1 2
//! 3 4
//! 5 6
//! 7 8
//! ```
//!
//! 230 patterns are the "BLOCK OCTANT-..." characters (Unicode 16, U+1CD00 to U+1CDE5), which the
//! standard assigns in increasing pattern order. The other 26 patterns already had a character in
//! an older block: 16 quadrant patterns (including blank and full) and 10 one-quarter blocks.

/// Glyph for each 2x4 pattern; bit i is cell i+1 in row-major order.
pub(crate) const OCTANTS: [char; 256] = build();

/// First and one-past-last code points of the "BLOCK OCTANT-..." range.
const OCTANT_FIRST: u32 = 0x1CD00;
const OCTANT_END: u32 = 0x1CDE6;

/// Quadrant characters indexed by mask (TL=1, TR=2, BL=4, BR=8).
const QUADRANTS: [char; 16] = [
	' ',        // blank
	'\u{2598}', // QUADRANT UPPER LEFT
	'\u{259D}', // QUADRANT UPPER RIGHT
	'\u{2580}', // UPPER HALF BLOCK
	'\u{2596}', // QUADRANT LOWER LEFT
	'\u{258C}', // LEFT HALF BLOCK
	'\u{259E}', // QUADRANT UPPER RIGHT AND LOWER LEFT
	'\u{259B}', // QUADRANT UPPER LEFT AND UPPER RIGHT AND LOWER LEFT
	'\u{2597}', // QUADRANT LOWER RIGHT
	'\u{259A}', // QUADRANT UPPER LEFT AND LOWER RIGHT
	'\u{2590}', // RIGHT HALF BLOCK
	'\u{259C}', // QUADRANT UPPER LEFT AND UPPER RIGHT AND LOWER RIGHT
	'\u{2584}', // LOWER HALF BLOCK
	'\u{2599}', // QUADRANT UPPER LEFT AND LOWER LEFT AND LOWER RIGHT
	'\u{259F}', // QUADRANT UPPER RIGHT AND LOWER LEFT AND LOWER RIGHT
	'\u{2588}', // FULL BLOCK
];

/// Octant pattern covered by each quadrant: TL, TR, BL, BR.
const QUADRANT_CELLS: [usize; 4] = [0x05, 0x0A, 0x50, 0xA0];

/// Patterns that are not in the octant block but have a character elsewhere.
const QUARTERS: [(usize, char); 10] = [
	(0x03, '\u{1FB82}'), // UPPER ONE QUARTER BLOCK
	(0x3F, '\u{1FB85}'), // UPPER THREE QUARTERS BLOCK
	(0xC0, '\u{2582}'),  // LOWER ONE QUARTER BLOCK
	(0xFC, '\u{2586}'),  // LOWER THREE QUARTERS BLOCK
	(0x14, '\u{1FBE6}'), // MIDDLE LEFT ONE QUARTER BLOCK
	(0x28, '\u{1FBE7}'), // MIDDLE RIGHT ONE QUARTER BLOCK
	(0x01, '\u{1CEA8}'), // LEFT HALF UPPER ONE QUARTER BLOCK
	(0x02, '\u{1CEAB}'), // RIGHT HALF UPPER ONE QUARTER BLOCK
	(0x40, '\u{1CEA3}'), // LEFT HALF LOWER ONE QUARTER BLOCK
	(0x80, '\u{1CEA0}'), // RIGHT HALF LOWER ONE QUARTER BLOCK
];

const fn build() -> [char; 256] {
	// '\0' marks a pattern that has no explicit character yet.
	let mut table = ['\0'; 256];

	let mut mask = 0;
	while mask < 16 {
		let mut pattern = 0;
		let mut quadrant = 0;
		while quadrant < 4 {
			if (mask >> quadrant) & 1 == 1 {
				pattern |= QUADRANT_CELLS[quadrant];
			}
			quadrant += 1;
		}
		table[pattern] = QUADRANTS[mask];
		mask += 1;
	}

	let mut i = 0;
	while i < QUARTERS.len() {
		let (pattern, glyph) = QUARTERS[i];
		assert!(table[pattern] == '\0', "pattern listed twice");
		table[pattern] = glyph;
		i += 1;
	}

	// Everything left takes the next octant character, in pattern order.
	let mut next = OCTANT_FIRST;
	let mut pattern = 0;
	while pattern < 256 {
		if table[pattern] == '\0' {
			table[pattern] = match char::from_u32(next) {
				Some(c) => c,
				None => panic!("invalid code point"),
			};
			next += 1;
		}
		pattern += 1;
	}
	assert!(next == OCTANT_END, "the exceptions must leave exactly 230 octant patterns");
	table
}

#[cfg(test)]
mod tests {
	use super::OCTANTS;
	use std::collections::HashSet;

	#[test]
	fn all_patterns_have_distinct_glyphs() {
		assert_eq!(OCTANTS.iter().collect::<HashSet<_>>().len(), 256);
	}

	#[test]
	fn known_patterns() {
		assert_eq!(OCTANTS[0x00], ' ');
		assert_eq!(OCTANTS[0xFF], '\u{2588}');
		assert_eq!(OCTANTS[0x03], '\u{1FB82}'); // top row
		assert_eq!(OCTANTS[0xFC], '\u{2586}'); // lower three quarters
		assert_eq!(OCTANTS[0x04], '\u{1CD00}'); // first octant character
		assert_eq!(OCTANTS[0xFE], '\u{1CDE5}'); // last octant character
	}
}
