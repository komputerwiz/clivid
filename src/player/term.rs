//! Full-screen terminal playback using crossterm for setup and input,
//! and raw escape sequences (truecolor) for drawing.

use crate::{ColorDepth, Paint, Painter, Video, format::Decoder};
use crossterm::{
	event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
	terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
	{cursor, execute},
};
use std::io::{self, Write};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct PlayOptions {
	/// Override the loop count from the file (0 = forever).
	pub loops: Option<u16>,
	/// Colour depth to draw with; detected from the environment when `None`.
	pub depth: Option<ColorDepth>,
}

/// Play a video full-screen until it ends or the user presses q, Esc or Ctrl-C.
pub fn play(video: &Video<'_>, opts: &PlayOptions) -> io::Result<()> {
	let _guard = TerminalGuard::enter()?;
	run(video, opts)
}

struct TerminalGuard;

impl TerminalGuard {
	fn enter() -> io::Result<Self> {
		terminal::enable_raw_mode()?;
		let guard = TerminalGuard;
		execute!(io::stdout(), EnterAlternateScreen, cursor::Hide)?;
		Ok(guard)
	}
}

impl Drop for TerminalGuard {
	fn drop(&mut self) {
		let mut out = io::stdout();
		let _ = out.write_all(b"\x1b[0m");
		let _ = execute!(out, cursor::Show, LeaveAlternateScreen);
		let _ = terminal::disable_raw_mode();
	}
}

enum Action {
	Quit,
	Resize(u16, u16),
}

fn poll_action(timeout: Duration) -> io::Result<Option<Action>> {
	if !event::poll(timeout)? {
		return Ok(None);
	}
	Ok(match event::read()? {
		Event::Key(KeyEvent { code, modifiers, kind, .. }) if kind != event::KeyEventKind::Release => match code {
			KeyCode::Char('q') | KeyCode::Esc => Some(Action::Quit),
			KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Some(Action::Quit),
			_ => None,
		},
		Event::Resize(w, h) => Some(Action::Resize(w, h)),
		_ => None,
	})
}

struct Screen {
	width: usize,
	height: usize,
	/// Clear and repaint everything on the next render.
	full: bool,
	small_shown: bool,
	out: Vec<u8>,
}

fn run(video: &Video<'_>, opts: &PlayOptions) -> io::Result<()> {
	let header = *video.header();
	if header.frame_count == 0 {
		return Ok(());
	}
	let (cols, rows) = (header.cols as usize, header.rows as usize);
	let to_io = |e: crate::Error| io::Error::new(io::ErrorKind::InvalidData, e);

	let (tw, th) = terminal::size()?;
	let mut screen = Screen {
		width: tw as usize,
		height: th as usize,
		full: true,
		small_shown: false,
		out: Vec::new(),
	};
	let painter = Painter::new(video, opts.depth.unwrap_or_else(ColorDepth::detect));
	let mut decoder = video.decoder();
	let mut dirty = vec![true; cols * rows];
	let loops = opts.loops.unwrap_or(header.loop_count);
	let mut played = 0u32;
	let mut deadline = Instant::now();

	loop {
		for frame in video.frames() {
			let frame = frame.map_err(to_io)?;
			decoder.apply_with(&frame, |i| dirty[i] = true).map_err(to_io)?;

			deadline += Duration::from_millis(frame.delay_ms as u64);
			let now = Instant::now();
			if now > deadline + Duration::from_millis(500) {
				// Fell far behind (e.g. process was suspended); don't try to catch up.
				deadline = now;
			}
			// When behind schedule, skip drawing. Dirty cells accumulate for the next frame.
			if now <= deadline {
				render(&mut screen, &painter, &decoder, &mut dirty)?;
			}

			loop {
				let remaining = deadline.saturating_duration_since(Instant::now());
				match poll_action(remaining)? {
					Some(Action::Quit) => return Ok(()),
					Some(Action::Resize(w, h)) => {
						screen.width = w as usize;
						screen.height = h as usize;
						screen.full = true;
						screen.small_shown = false;
					}
					None => {}
				}
				if remaining.is_zero() {
					break;
				}
			}
		}

		played += 1;
		if loops != 0 && played >= loops as u32 {
			return Ok(());
		}
	}
}

fn render(screen: &mut Screen, painter: &Painter, decoder: &Decoder, dirty: &mut [bool]) -> io::Result<()> {
	let (cols, rows) = (decoder.cols(), decoder.rows());
	let out = &mut screen.out;
	out.clear();

	if screen.width < cols || screen.height < rows {
		if !screen.small_shown {
			screen.small_shown = true;
			write!(out, "\x1b[0m\x1b[2J\x1b[1;1Hterminal too small: need {cols}x{rows}, have {}x{}", screen.width, screen.height)?;
			flush(out)?;
		}
		return Ok(());
	}
	if screen.small_shown {
		screen.small_shown = false;
		screen.full = true;
	}
	if screen.full {
		screen.full = false;
		dirty.fill(true);
		out.extend_from_slice(b"\x1b[0m\x1b[2J");
	}

	if !dirty.iter().any(|&d| d) {
		return Ok(());
	}

	let x0 = (screen.width - cols) / 2;
	let y0 = (screen.height - rows) / 2;

	out.extend_from_slice(b"\x1b[?2026h"); // begin synchronized update
	let mut next_pos: Option<usize> = None;
	let (mut cur_fg, mut cur_bg) = (None, None);
	let mut wrote = false;

	for (i, d) in dirty.iter_mut().enumerate() {
		if !*d {
			continue;
		}
		*d = false;
		wrote = true;

		if next_pos != Some(i) || i % cols == 0 {
			write!(out, "\x1b[{};{}H", y0 + i / cols + 1, x0 + i % cols + 1)?;
		}
		let styled = painter.style(decoder.cells()[i]);
		if cur_fg != Some(styled.fg) {
			write_sgr(out, styled.fg, false)?;
			cur_fg = Some(styled.fg);
		}
		if cur_bg != Some(styled.bg) {
			write_sgr(out, styled.bg, true)?;
			cur_bg = Some(styled.bg);
		}
		let mut buf = [0u8; 4];
		out.extend_from_slice(styled.ch.encode_utf8(&mut buf).as_bytes());
		next_pos = Some(i + 1);
	}

	if wrote {
		out.extend_from_slice(b"\x1b[0m");
	}
	out.extend_from_slice(b"\x1b[?2026l"); // end synchronized update
	flush(out)
}

/// Append the escape sequence that selects `paint` as the foreground or background.
fn write_sgr(out: &mut Vec<u8>, paint: Paint, background: bool) -> io::Result<()> {
	let (extended, default) = if background { (48, 49) } else { (38, 39) };
	match paint {
		Paint::Default => write!(out, "\x1b[{default}m"),
		Paint::Ansi16(i) => {
			// 30-37 / 90-97 for the foreground; backgrounds are 10 higher.
			let base = if i < 8 { 30 + i as u32 } else { 90 + i as u32 - 8 };
			write!(out, "\x1b[{}m", base + if background { 10 } else { 0 })
		}
		Paint::Ansi256(i) => write!(out, "\x1b[{extended};5;{i}m"),
		Paint::Rgb(c) => write!(out, "\x1b[{extended};2;{};{};{}m", c.r, c.g, c.b),
	}
}

fn flush(out: &[u8]) -> io::Result<()> {
	let mut stdout = io::stdout().lock();
	stdout.write_all(out)?;
	stdout.flush()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Rgb;

	fn sgr(paint: Paint, background: bool) -> String {
		let mut out = Vec::new();
		write_sgr(&mut out, paint, background).unwrap();
		String::from_utf8(out).unwrap()
	}

	#[test]
	fn sgr_sequences() {
		assert_eq!(sgr(Paint::Rgb(Rgb::new(1, 2, 3)), false), "\x1b[38;2;1;2;3m");
		assert_eq!(sgr(Paint::Rgb(Rgb::new(1, 2, 3)), true), "\x1b[48;2;1;2;3m");
		assert_eq!(sgr(Paint::Ansi256(196), false), "\x1b[38;5;196m");
		assert_eq!(sgr(Paint::Ansi256(21), true), "\x1b[48;5;21m");
		assert_eq!(sgr(Paint::Ansi16(1), false), "\x1b[31m");
		assert_eq!(sgr(Paint::Ansi16(9), false), "\x1b[91m");
		assert_eq!(sgr(Paint::Ansi16(4), true), "\x1b[44m");
		assert_eq!(sgr(Paint::Ansi16(15), true), "\x1b[107m");
		assert_eq!(sgr(Paint::Default, false), "\x1b[39m");
		assert_eq!(sgr(Paint::Default, true), "\x1b[49m");
	}
}
