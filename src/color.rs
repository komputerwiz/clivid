//! Color depth detection and downgrading for terminals without truecolor.

use crate::{Cell, Mode, Rgb, Video};
use std::str::FromStr;

/// How many colors a terminal can show. Ordered from the fewest to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ColorDepth {
	/// No color: default foreground and background only.
	Mono,
	/// The 16 standard ANSI colors.
	Ansi16,
	/// The xterm 256-color palette.
	Ansi256,
	/// 24-bit color.
	TrueColor,
}

impl ColorDepth {
	/// Every depth, from the richest to mono.
	pub const ALL: [ColorDepth; 4] = [ColorDepth::TrueColor, ColorDepth::Ansi256, ColorDepth::Ansi16, ColorDepth::Mono];

	/// Best guess for the current terminal, from `NO_COLOR`, `COLORTERM`, `TERM` and `TERM_PROGRAM`.
	pub fn detect() -> Self {
		Self::detect_from(|key| std::env::var(key).ok())
	}

	/// Like [`detect`](Self::detect), reading variables through `get` instead of the environment.
	pub fn detect_from(get: impl Fn(&str) -> Option<String>) -> Self {
		let var = |key: &str| get(key).filter(|v| !v.is_empty());
		let term = var("TERM").unwrap_or_default();

		// https://no-color.org: any non-empty value disables color.
		if var("NO_COLOR").is_some() || term == "dumb" {
			return ColorDepth::Mono;
		}
		if matches!(var("COLORTERM").as_deref(), Some("truecolor" | "24bit")) || term.contains("direct") {
			return ColorDepth::TrueColor;
		}
		// Terminal.app only does 256 colors even though it sets TERM=xterm-256color.
		if var("TERM_PROGRAM").as_deref() == Some("Apple_Terminal") || term.contains("256color") {
			return ColorDepth::Ansi256;
		}
		ColorDepth::Ansi16
	}

	/// The name used on the command line: `mono`, `16`, `256` or `truecolor`.
	pub fn name(self) -> &'static str {
		match self {
			ColorDepth::Mono => "mono",
			ColorDepth::Ansi16 => "16",
			ColorDepth::Ansi256 => "256",
			ColorDepth::TrueColor => "truecolor",
		}
	}
}

impl FromStr for ColorDepth {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, String> {
		match s {
			"truecolor" | "24bit" => Ok(ColorDepth::TrueColor),
			"256" => Ok(ColorDepth::Ansi256),
			"16" => Ok(ColorDepth::Ansi16),
			"mono" | "none" => Ok(ColorDepth::Mono),
			_ => Err(format!("unknown color depth '{s}' (expected truecolor, 256, 16 or mono)")),
		}
	}
}

/// A color as a terminal will be asked to show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Paint {
	/// The terminal's own default foreground or background.
	Default,
	/// Standard color 0..=15.
	Ansi16(u8),
	/// xterm palette index 16..=255.
	Ansi256(u8),
	/// A 24-bit color.
	Rgb(Rgb),
}

impl Paint {
	/// The closest paint to `color` that a terminal of the given depth can show.
	pub fn from_rgb(color: Rgb, depth: ColorDepth) -> Paint {
		match depth {
			ColorDepth::Mono => Paint::Default,
			ColorDepth::Ansi16 => Paint::Ansi16(nearest_ansi16(color)),
			ColorDepth::Ansi256 => Paint::Ansi256(nearest_ansi256(color)),
			ColorDepth::TrueColor => Paint::Rgb(color),
		}
	}
}

/// Weighted distance that tracks perceived difference better than plain RGB distance.
fn distance(a: Rgb, b: Rgb) -> i64 {
	let rmean = (a.r as i64 + b.r as i64) / 2;
	let (dr, dg, db) = (a.r as i64 - b.r as i64, a.g as i64 - b.g as i64, a.b as i64 - b.b as i64);
	(512 + rmean) * dr * dr + 1024 * dg * dg + (767 - rmean) * db * db
}

/// xterm's default values for colors 0..=15.
const ANSI16: [Rgb; 16] = [
	Rgb::new(0, 0, 0),
	Rgb::new(205, 0, 0),
	Rgb::new(0, 205, 0),
	Rgb::new(205, 205, 0),
	Rgb::new(0, 0, 238),
	Rgb::new(205, 0, 205),
	Rgb::new(0, 205, 205),
	Rgb::new(229, 229, 229),
	Rgb::new(127, 127, 127),
	Rgb::new(255, 0, 0),
	Rgb::new(0, 255, 0),
	Rgb::new(255, 255, 0),
	Rgb::new(92, 92, 255),
	Rgb::new(255, 0, 255),
	Rgb::new(0, 255, 255),
	Rgb::new(255, 255, 255),
];

pub(crate) fn nearest_ansi16(color: Rgb) -> u8 {
	(0..16u8).min_by_key(|&i| distance(ANSI16[i as usize], color)).unwrap()
}

/// Nearest of the 6x6x6 color cube (16..=231) and the gray ramp (232..=255).
/// Colors 0..=15 are skipped because terminal themes redefine them.
pub(crate) fn nearest_ansi256(color: Rgb) -> u8 {
	const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
	let level = |v: u8| (0..6).min_by_key(|&i| (LEVELS[i] as i32 - v as i32).abs()).unwrap();
	let (r, g, b) = (level(color.r), level(color.g), level(color.b));
	let cube = Rgb::new(LEVELS[r], LEVELS[g], LEVELS[b]);

	let mean = (color.r as u32 + color.g as u32 + color.b as u32) / 3;
	let step = ((mean.saturating_sub(8) + 5) / 10).min(23) as u8; // gray i is 8 + 10 * i
	let gray_level = 8 + 10 * step;
	let gray = Rgb::new(gray_level, gray_level, gray_level);

	if distance(gray, color) < distance(cube, color) { 232 + step } else { (16 + 36 * r + 6 * g + b) as u8 }
}

/// A cell ready to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Styled {
	/// The character to print.
	pub ch: char,
	/// Foreground color.
	pub fg: Paint,
	/// Background color.
	pub bg: Paint,
}

/// Converts a video's cells to drawable characters and colors at a given color depth.
///
/// Mono has no color to show shapes with, so each sub-pixel is thresholded on
/// brightness and drawn lit or unlit. Braille and Ascii cells already encode
/// their shape in the glyph and are left alone.
#[derive(Clone, Debug)]
pub struct Painter {
	mode: Mode,
	depth: ColorDepth,
	paints: [Paint; 256],
	lit: [bool; 256],
	full_mask: u8,
}

const MONO_THRESHOLD: f32 = 127.0;

impl Painter {
	/// A painter for the video's mode and palette at the given depth.
	pub fn new(video: &Video<'_>, depth: ColorDepth) -> Self {
		let mode = video.header().mode;
		let mut paints = [Paint::Default; 256];
		let mut lit = [false; 256];
		for i in 0..=255u8 {
			let c = video.color(i);
			paints[i as usize] = Paint::from_rgb(c, depth);
			lit[i as usize] = 0.2126 * c.r as f32 + 0.7152 * c.g as f32 + 0.0722 * c.b as f32 > MONO_THRESHOLD;
		}
		let (ppx, ppy) = mode.pixels_per_cell();
		let full_mask = ((1u16 << (ppx * ppy)) - 1) as u8;
		Painter { mode, depth, paints, lit, full_mask }
	}

	/// The depth this painter draws at.
	pub fn depth(&self) -> ColorDepth {
		self.depth
	}

	/// The character and colors to draw for `cell`.
	pub fn style(&self, cell: Cell) -> Styled {
		if self.depth != ColorDepth::Mono {
			return Styled { ch: self.mode.glyph_char(cell.glyph), fg: self.paints[cell.fg as usize], bg: self.paints[cell.bg as usize] };
		}

		let glyph = if self.mode.is_two_color() {
			let shape = cell.glyph & self.full_mask;
			match (self.lit[cell.fg as usize], self.lit[cell.bg as usize]) {
				(true, true) => self.full_mask,
				(false, false) => 0,
				(true, false) => shape,
				(false, true) => !shape & self.full_mask,
			}
		} else {
			cell.glyph
		};
		Styled { ch: self.mode.glyph_char(glyph), fg: Paint::Default, bg: Paint::Default }
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Writer;

	fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
		move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
	}

	#[test]
	fn detects_depth_from_environment() {
		use ColorDepth::*;
		assert_eq!(ColorDepth::detect_from(env(&[("COLORTERM", "truecolor"), ("TERM", "xterm-256color")])), TrueColor);
		assert_eq!(ColorDepth::detect_from(env(&[("COLORTERM", "24bit")])), TrueColor);
		assert_eq!(ColorDepth::detect_from(env(&[("TERM", "xterm-256color")])), Ansi256);
		assert_eq!(ColorDepth::detect_from(env(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", "Apple_Terminal")])), Ansi256);
		assert_eq!(ColorDepth::detect_from(env(&[("TERM", "xterm-direct")])), TrueColor);
		assert_eq!(ColorDepth::detect_from(env(&[("TERM", "xterm")])), Ansi16);
		assert_eq!(ColorDepth::detect_from(env(&[])), Ansi16);
		assert_eq!(ColorDepth::detect_from(env(&[("TERM", "dumb")])), Mono);
		// NO_COLOR wins over everything, but an empty value is ignored.
		assert_eq!(ColorDepth::detect_from(env(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")])), Mono);
		assert_eq!(ColorDepth::detect_from(env(&[("NO_COLOR", ""), ("COLORTERM", "truecolor")])), TrueColor);
	}

	#[test]
	fn names_round_trip() {
		for d in ColorDepth::ALL {
			assert_eq!(d.name().parse::<ColorDepth>(), Ok(d));
		}
		assert!("rainbow".parse::<ColorDepth>().is_err());
	}

	#[test]
	fn ansi256_conversion() {
		assert_eq!(nearest_ansi256(Rgb::new(0, 0, 0)), 16);
		assert_eq!(nearest_ansi256(Rgb::new(255, 255, 255)), 231);
		assert_eq!(nearest_ansi256(Rgb::new(255, 0, 0)), 196);
		assert_eq!(nearest_ansi256(Rgb::new(0, 0, 255)), 21);
		// Mid grays use the gray ramp rather than the sparse cube.
		assert_eq!(nearest_ansi256(Rgb::new(128, 128, 128)), 244);
		assert_eq!(nearest_ansi256(Rgb::new(95, 135, 175)), 16 + 36 + 6 * 2 + 3);
	}

	#[test]
	fn ansi16_conversion() {
		assert_eq!(nearest_ansi16(Rgb::new(0, 0, 0)), 0);
		assert_eq!(nearest_ansi16(Rgb::new(255, 0, 0)), 9);
		assert_eq!(nearest_ansi16(Rgb::new(200, 10, 10)), 1);
		assert_eq!(nearest_ansi16(Rgb::new(250, 250, 250)), 15);
		assert_eq!(nearest_ansi16(Rgb::new(120, 120, 120)), 8);
	}

	fn two_color_video(mode: Mode) -> Vec<u8> {
		let palette = vec![Rgb::new(0, 0, 0), Rgb::new(255, 255, 255), Rgb::new(255, 0, 0)];
		let mut w = Writer::new(mode, 1, 1, palette, 100).unwrap();
		w.push_frame(&[Cell::default()], 0).unwrap();
		w.finish()
	}

	#[test]
	fn mono_keeps_the_bright_side_of_a_split_cell() {
		let bytes = two_color_video(Mode::HalfBlock);
		let video = Video::parse(&bytes).unwrap();
		let p = Painter::new(&video, ColorDepth::Mono);
		let style = |glyph, fg, bg| p.style(Cell { glyph, fg, bg }).ch;

		// Top half is white, bottom is black: upper half block.
		assert_eq!(style(1, 1, 0), '▀');
		// Top half is black, bottom is white: the shape is inverted to keep the white part.
		assert_eq!(style(1, 0, 1), '▄');
		// Both bright or both dark.
		assert_eq!(style(1, 1, 1), '█');
		assert_eq!(style(1, 0, 0), ' ');
		// Red is dark by luma (0.2126 * 255 < 127).
		assert_eq!(style(1, 2, 0), ' ');

		let s = p.style(Cell { glyph: 1, fg: 1, bg: 0 });
		assert_eq!((s.fg, s.bg), (Paint::Default, Paint::Default));
	}

	#[test]
	fn color_depths_map_palette_entries() {
		let bytes = two_color_video(Mode::Quadrant);
		let video = Video::parse(&bytes).unwrap();
		let cell = Cell { glyph: 5, fg: 2, bg: 0 };

		let s = Painter::new(&video, ColorDepth::TrueColor).style(cell);
		assert_eq!((s.ch, s.fg, s.bg), ('▌', Paint::Rgb(Rgb::new(255, 0, 0)), Paint::Rgb(Rgb::new(0, 0, 0))));
		let s = Painter::new(&video, ColorDepth::Ansi256).style(cell);
		assert_eq!((s.fg, s.bg), (Paint::Ansi256(196), Paint::Ansi256(16)));
		let s = Painter::new(&video, ColorDepth::Ansi16).style(cell);
		assert_eq!((s.fg, s.bg), (Paint::Ansi16(9), Paint::Ansi16(0)));
	}

	#[test]
	fn mono_leaves_braille_and_ascii_glyphs_alone() {
		for mode in [Mode::Braille, Mode::Ascii] {
			let bytes = two_color_video(mode);
			let video = Video::parse(&bytes).unwrap();
			let cell = Cell { glyph: 3, fg: 2, bg: 0 };
			assert_eq!(Painter::new(&video, ColorDepth::Mono).style(cell).ch, mode.glyph_char(3));
		}
	}
}
