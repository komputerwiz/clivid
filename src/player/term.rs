//! Full-screen terminal playback using crossterm for setup and input,
//! and raw escape sequences (truecolor) for drawing.
//!
//! Keys: `q`, Esc or Ctrl-C quit; space pauses; Left and Right seek by 5 seconds; `+` and `-`
//! change the speed; `0` resets it; `r` restarts.

use crate::{ColorDepth, Paint, Painter, Playback, PlaybackOptions, Video, format::Decoder};
use crossterm::{
	event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
	terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
	{cursor, execute},
};
use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Settings for [`play`]. Build one with [`Default`] and the setter methods.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct PlayOptions {
	/// Loops, range, speed and frame rate limit; see [`PlaybackOptions`].
	pub playback: PlaybackOptions,
	/// Color depth to draw with; detected from the environment when `None`.
	pub depth: Option<ColorDepth>,
	/// Draw in place below the cursor instead of on the alternate screen, and leave the last
	/// frame on screen afterwards. The terminal must be at least as large as the video.
	pub inline: bool,
}

impl PlayOptions {
	setters! {
		set playback: PlaybackOptions,
		some depth: ColorDepth,
		set inline: bool,
	}
}

/// How far a seek key jumps, in video time.
const SEEK_STEP: Duration = Duration::from_secs(5);
/// What `+` and `-` multiply the speed by, and the limits it stays within.
const SPEED_STEP: f64 = 1.25;
const SPEED_RANGE: (f64, f64) = (0.05, 20.0);
/// Longest wait for input when nothing is scheduled (paused).
const IDLE_WAIT: Duration = Duration::from_secs(3600);

/// Play a video full-screen until it ends or the user presses q, Esc or Ctrl-C.
pub fn play(video: &Video<'_>, opts: &PlayOptions) -> io::Result<()> {
	let header = *video.header();
	if header.frame_count == 0 {
		return Ok(());
	}
	// Check the options before touching the terminal so that an error prints normally.
	let playback = Playback::with_options(video, &opts.playback).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
	if opts.inline {
		let (tw, th) = terminal::size()?;
		if (tw as usize) < header.cols as usize || (th as usize) < header.rows as usize {
			let message = format!("terminal too small: need {}x{}, have {tw}x{th}", header.cols, header.rows);
			return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
		}
	}
	let _guard = TerminalGuard::enter(opts.inline.then_some(header.rows))?;
	run(video, opts, playback)
}

/// Restores the terminal when dropped, even on an error or panic.
struct TerminalGuard {
	/// For inline playback, the height of the picture; the cursor ends up below it.
	inline_rows: Option<u16>,
}

impl TerminalGuard {
	fn enter(inline_rows: Option<u16>) -> io::Result<Self> {
		terminal::enable_raw_mode()?;
		let guard = TerminalGuard { inline_rows };
		match inline_rows {
			None => execute!(io::stdout(), EnterAlternateScreen, cursor::Hide)?,
			Some(rows) => {
				// Make room by scrolling, then come back to the top of the picture.
				let mut out = io::stdout().lock();
				for _ in 0..rows {
					out.write_all(b"\r\n")?;
				}
				execute!(out, cursor::MoveUp(rows), cursor::Hide)?;
			}
		}
		Ok(guard)
	}
}

impl Drop for TerminalGuard {
	fn drop(&mut self) {
		let mut out = io::stdout();
		let _ = out.write_all(b"\x1b[0m");
		match self.inline_rows {
			None => {
				let _ = execute!(out, cursor::Show, LeaveAlternateScreen);
			}
			Some(rows) => {
				// Playing always leaves the cursor at the top of the picture.
				let _ = execute!(out, cursor::MoveDown(rows), cursor::MoveToColumn(0), cursor::Show);
			}
		}
		let _ = terminal::disable_raw_mode();
	}
}

enum Action {
	Quit,
	Resize(u16, u16),
	TogglePause,
	Seek { forward: bool },
	SpeedUp,
	SlowDown,
	ResetSpeed,
	Restart,
}

fn poll_action(timeout: Duration) -> io::Result<Option<Action>> {
	if !event::poll(timeout)? {
		return Ok(None);
	}
	Ok(match event::read()? {
		Event::Key(KeyEvent { code, modifiers, kind, .. }) if kind != event::KeyEventKind::Release => match code {
			KeyCode::Char('q') | KeyCode::Esc => Some(Action::Quit),
			KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Some(Action::Quit),
			KeyCode::Char(' ') => Some(Action::TogglePause),
			KeyCode::Left => Some(Action::Seek { forward: false }),
			KeyCode::Right => Some(Action::Seek { forward: true }),
			KeyCode::Char('+' | '=') => Some(Action::SpeedUp),
			KeyCode::Char('-' | '_') => Some(Action::SlowDown),
			KeyCode::Char('0') => Some(Action::ResetSpeed),
			KeyCode::Char('r') => Some(Action::Restart),
			_ => None,
		},
		Event::Resize(w, h) => Some(Action::Resize(w, h)),
		_ => None,
	})
}

struct Screen {
	width: usize,
	height: usize,
	/// Draw below the cursor instead of centered on a cleared screen.
	inline: bool,
	/// Clear and repaint everything on the next render.
	full: bool,
	small_shown: bool,
	out: Vec<u8>,
}

fn run(video: &Video<'_>, opts: &PlayOptions, mut playback: Playback) -> io::Result<()> {
	let header = *video.header();
	let (cols, rows) = (header.cols as usize, header.rows as usize);
	let to_io = |e: crate::Error| io::Error::new(io::ErrorKind::InvalidData, e);

	let (tw, th) = terminal::size()?;
	let mut screen =
		Screen { width: tw as usize, height: th as usize, inline: opts.inline, full: true, small_shown: false, out: Vec::new() };
	let painter = Painter::new(video, opts.depth.unwrap_or_else(ColorDepth::detect));
	// The first frame is already applied, and nothing has been drawn yet.
	let mut dirty = vec![true; cols * rows];
	render(&mut screen, &painter, playback.decoder(), &mut dirty)?;

	let mut last = Instant::now();
	loop {
		if playback.is_finished() {
			// Draw a last change that the frame rate limit held back.
			return render(&mut screen, &painter, playback.decoder(), &mut dirty);
		}

		let wait = playback.until_next_change().unwrap_or(IDLE_WAIT);
		let action = poll_action(wait)?;

		// Tick before acting on a key, so that time spent paused is dropped by the paused
		// playback instead of being played after a resume, and a long gap (the process was
		// suspended) is not caught up on.
		let now = Instant::now();
		let dt = now.duration_since(last).min(wait.saturating_add(Duration::from_millis(500)));
		last = now;
		let mut redraw = playback.tick_with(video, dt, |i| dirty[i] = true).map_err(to_io)?;

		if let Some(action) = action {
			redraw = true;
			match action {
				Action::Quit => return Ok(()),
				Action::Resize(w, h) => {
					screen.width = w as usize;
					screen.height = h as usize;
					screen.full = true;
					screen.small_shown = false;
				}
				Action::TogglePause => playback.set_paused(!playback.is_paused()),
				Action::Seek { forward } => {
					let position = playback.position();
					let target = if forward { position.saturating_add(SEEK_STEP) } else { position.saturating_sub(SEEK_STEP) };
					playback.seek_with(video, target, |i| dirty[i] = true).map_err(to_io)?;
				}
				Action::SpeedUp => playback.set_speed((playback.speed() * SPEED_STEP).min(SPEED_RANGE.1)).map_err(to_io)?,
				Action::SlowDown => playback.set_speed((playback.speed() / SPEED_STEP).max(SPEED_RANGE.0)).map_err(to_io)?,
				Action::ResetSpeed => playback.set_speed(1.0).map_err(to_io)?,
				Action::Restart => playback.restart_with(|i| dirty[i] = true),
			}
		}
		if redraw {
			render(&mut screen, &painter, playback.decoder(), &mut dirty)?;
		}
	}
}

/// Move the cursor within an inline picture, whose top-left is where the cursor was left
/// at the start of every render. `at` is the cursor's current (column, row) in the picture.
fn move_inline(out: &mut Vec<u8>, at: &mut (usize, usize), x: usize, y: usize) -> io::Result<()> {
	if y > at.1 {
		write!(out, "\x1b[{}B", y - at.1)?;
	} else if y < at.1 {
		write!(out, "\x1b[{}A", at.1 - y)?;
	}
	out.push(b'\r');
	if x > 0 {
		write!(out, "\x1b[{x}C")?;
	}
	*at = (x, y);
	Ok(())
}

fn render(screen: &mut Screen, painter: &Painter, decoder: &Decoder, dirty: &mut [bool]) -> io::Result<()> {
	let (cols, rows) = (decoder.cols(), decoder.rows());
	let out = &mut screen.out;
	out.clear();

	if !screen.inline && (screen.width < cols || screen.height < rows) {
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
		if !screen.inline {
			out.extend_from_slice(b"\x1b[0m\x1b[2J");
		}
	}

	if !dirty.iter().any(|&d| d) {
		return Ok(());
	}

	let (x0, y0) = if screen.inline { (0, 0) } else { ((screen.width - cols) / 2, (screen.height - rows) / 2) };

	out.extend_from_slice(b"\x1b[?2026h"); // begin synchronized update
	let mut next_pos: Option<usize> = None;
	let (mut cur_fg, mut cur_bg) = (None, None);
	let mut wrote = false;
	let mut at = (0usize, 0usize);

	for (i, d) in dirty.iter_mut().enumerate() {
		if !*d {
			continue;
		}
		*d = false;
		wrote = true;

		if next_pos != Some(i) || i % cols == 0 {
			if screen.inline {
				move_inline(out, &mut at, i % cols, i / cols)?;
			} else {
				write!(out, "\x1b[{};{}H", y0 + i / cols + 1, x0 + i % cols + 1)?;
			}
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
	if screen.inline {
		// Leave the cursor at the top of the picture, where the next render starts.
		move_inline(out, &mut at, 0, 0)?;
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
