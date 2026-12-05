//! A [ratatui](https://ratatui.rs) widget that plays a video inside a TUI.
//!
//! ```
//! # use clivid::{Playback, Video, ratatui::VideoWidget};
//! # use ratatui::{Terminal, backend::TestBackend, layout::Rect};
//! # use std::time::Instant;
//! # static EGG: &[u8] = include_bytes!("../examples/assets/egg.cvid");
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let mut terminal = Terminal::new(TestBackend::new(80, 24))?;
//! # let area = Rect::new(0, 0, 80, 24);
//! # let last_frame = Instant::now();
//! // EGG holds the bytes of a .cvid file, for example from `include_bytes!`.
//! let video = Video::parse(EGG)?;
//! let widget = VideoWidget::new(&video);
//! let mut playback = Playback::new(&video)?;
//!
//! // Each pass through the draw loop:
//! playback.tick(&video, last_frame.elapsed())?;
//! terminal.draw(|frame| frame.render_stateful_widget(&widget, area, &mut playback))?;
//! # Ok(())
//! # }
//! ```
//!
//! This is built on `ratatui-core` 0.1, the version shared with `ratatui` 0.30. For another
//! ratatui version, [`crate::Painter`] and [`crate::Playback`] give you everything needed
//! to write the equivalent adapter in a few lines.

use crate::{ColorDepth, Paint, Painter, Playback, Video};
use ratatui_core::{buffer::Buffer, layout::Rect, style::Color, widgets::StatefulWidget};

/// Playback state for [`VideoWidget`]; an alias of [`Playback`].
pub type VideoState = Playback;

/// Draws the current frame of a [`Playback`], centered in the area it is given.
///
/// If the area is smaller than the video, the center of the picture is shown.
/// Cells outside the picture are left untouched, so render a `Clear` or background first
/// if the area may be reused.
#[derive(Clone)]
pub struct VideoWidget {
	painter: Painter,
	cols: u16,
	rows: u16,
}

impl VideoWidget {
	/// Use the color depth detected from the environment (`COLORTERM`, `TERM`, `NO_COLOR`).
	pub fn new(video: &Video<'_>) -> Self {
		Self::with_depth(video, ColorDepth::detect())
	}

	/// Use a given color depth instead of detecting one.
	pub fn with_depth(video: &Video<'_>, depth: ColorDepth) -> Self {
		let header = video.header();
		Self { painter: Painter::new(video, depth), cols: header.cols, rows: header.rows }
	}

	/// Size of the picture in terminal cells, for laying out an area that fits it.
	pub fn size(&self) -> (u16, u16) {
		(self.cols, self.rows)
	}
}

fn color(paint: Paint) -> Color {
	match paint {
		Paint::Default => Color::Reset,
		// Named colors become plain 30-37 / 90-97 escapes, which 16-color terminals understand.
		Paint::Ansi16(i) => match i {
			0 => Color::Black,
			1 => Color::Red,
			2 => Color::Green,
			3 => Color::Yellow,
			4 => Color::Blue,
			5 => Color::Magenta,
			6 => Color::Cyan,
			7 => Color::Gray,
			8 => Color::DarkGray,
			9 => Color::LightRed,
			10 => Color::LightGreen,
			11 => Color::LightYellow,
			12 => Color::LightBlue,
			13 => Color::LightMagenta,
			14 => Color::LightCyan,
			_ => Color::White,
		},
		Paint::Ansi256(i) => Color::Indexed(i),
		Paint::Rgb(c) => Color::Rgb(c.r, c.g, c.b),
	}
}

impl StatefulWidget for &VideoWidget {
	type State = Playback;

	fn render(self, area: Rect, buf: &mut Buffer, state: &mut Playback) {
		let decoder = state.decoder();
		let (cols, rows) = (decoder.cols() as i32, decoder.rows() as i32);
		// Offsets are negative when the picture is larger than the area.
		let x0 = (area.width as i32 - cols).div_euclid(2);
		let y0 = (area.height as i32 - rows).div_euclid(2);

		for row in 0..rows {
			let y = y0 + row;
			if y < 0 || y >= area.height as i32 {
				continue;
			}
			for col in 0..cols {
				let x = x0 + col;
				if x < 0 || x >= area.width as i32 {
					continue;
				}
				let styled = self.painter.style(decoder.cell(col as usize, row as usize));
				let cell = &mut buf[(area.x + x as u16, area.y + y as u16)];
				cell.set_char(styled.ch).set_fg(color(styled.fg)).set_bg(color(styled.bg));
			}
		}
	}
}

impl StatefulWidget for VideoWidget {
	type State = Playback;

	fn render(self, area: Rect, buf: &mut Buffer, state: &mut Playback) {
		StatefulWidget::render(&self, area, buf, state)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Cell, Mode, Rgb, Writer};

	/// A 3x2 half-block video: top row is red-over-blue cells, bottom row is white.
	fn video_bytes() -> Vec<u8> {
		let palette = vec![Rgb::new(255, 0, 0), Rgb::new(0, 0, 255), Rgb::new(255, 255, 255)];
		let mut w = Writer::new(Mode::HalfBlock, 3, 2, palette, 100).unwrap();
		let split = Cell { glyph: 1, fg: 0, bg: 1 };
		let white = Cell { glyph: 0, fg: 2, bg: 2 };
		w.push_frame(&[split, split, split, white, white, white], 0).unwrap();
		w.finish()
	}

	#[test]
	fn draws_centered_with_colors() {
		let bytes = video_bytes();
		let video = Video::parse(&bytes).unwrap();
		let widget = VideoWidget::with_depth(&video, ColorDepth::TrueColor);
		assert_eq!(widget.size(), (3, 2));
		let mut state = Playback::new(&video).unwrap();

		let area = Rect::new(2, 1, 9, 4); // picture is 3x2, so it starts at (2 + 3, 1 + 1)
		let mut buf = Buffer::empty(Rect::new(0, 0, 12, 6));
		StatefulWidget::render(&widget, area, &mut buf, &mut state);

		let top_left = &buf[(5, 2)];
		assert_eq!(top_left.symbol(), "▀");
		assert_eq!((top_left.fg, top_left.bg), (Color::Rgb(255, 0, 0), Color::Rgb(0, 0, 255)));
		let bottom_right = &buf[(7, 3)];
		assert_eq!(bottom_right.symbol(), " ");
		assert_eq!(bottom_right.bg, Color::Rgb(255, 255, 255));
		// Nothing is drawn outside the picture.
		assert_eq!(buf[(4, 2)].symbol(), " ");
		assert_eq!(buf[(4, 2)].bg, Color::Reset);
		assert_eq!(buf[(8, 2)].bg, Color::Reset);
		assert_eq!(buf[(5, 1)].bg, Color::Reset);
		assert_eq!(buf[(5, 4)].bg, Color::Reset);
	}

	#[test]
	fn crops_instead_of_overflowing_a_small_area() {
		let bytes = video_bytes();
		let video = Video::parse(&bytes).unwrap();
		let widget = VideoWidget::with_depth(&video, ColorDepth::TrueColor);
		let mut state = Playback::new(&video).unwrap();

		// 1x1 area inside a bigger buffer: only the middle cell of the middle column fits.
		let mut buf = Buffer::empty(Rect::new(0, 0, 5, 5));
		StatefulWidget::render(&widget, Rect::new(2, 2, 1, 1), &mut buf, &mut state);
		let drawn: Vec<_> = (0..5).flat_map(|y| (0..5).map(move |x| (x, y))).filter(|&p| buf[p].bg != Color::Reset).collect();
		assert_eq!(drawn, [(2, 2)]);

		// A zero-sized area is fine.
		StatefulWidget::render(&widget, Rect::new(0, 0, 0, 0), &mut buf, &mut state);
	}

	#[test]
	fn color_depth_changes_the_colors_used() {
		let bytes = video_bytes();
		let video = Video::parse(&bytes).unwrap();
		let mut state = Playback::new(&video).unwrap();
		let area = Rect::new(0, 0, 3, 2);

		for (depth, fg, symbol) in [
			(ColorDepth::Ansi256, Color::Indexed(196), "▀"),
			(ColorDepth::Ansi16, Color::LightRed, "▀"),
			// Red and blue are both dark by brightness, so mono leaves that cell blank.
			(ColorDepth::Mono, Color::Reset, " "),
		] {
			let mut buf = Buffer::empty(area);
			StatefulWidget::render(VideoWidget::with_depth(&video, depth), area, &mut buf, &mut state);
			assert_eq!((buf[(0, 0)].fg, buf[(0, 0)].symbol()), (fg, symbol), "{depth:?}");
			if depth == ColorDepth::Mono {
				assert_eq!(buf[(0, 1)].symbol(), "█"); // the white row
			}
		}
	}
}
