//! Drives `clivid play` through a pty made by `script` (util-linux) and checks the timing and
//! the escape sequences it writes. Skipped, with a note, when `script` is not util-linux's.
//!
//! The timing checks are loose on purpose: they separate "about right" from "clearly wrong"
//! (a pause that is played back as one jump, a player that never exits) and nothing finer, so
//! they do not flake on a busy machine.
#![cfg(feature = "cli")]

use clivid::{Cell, Mode, Rgb, Writer};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const ALT_ON: &[u8] = b"\x1b[?1049h";
const ALT_OFF: &[u8] = b"\x1b[?1049l";
const CURSOR_HIDE: &[u8] = b"\x1b[?25l";
const CURSOR_SHOW: &[u8] = b"\x1b[?25h";
/// Starts the output of one drawn frame; ends with `\x1b[?2026l`.
const FRAME_START: &[u8] = b"\x1b[?2026h";

const COLS: u16 = 8;
const ROWS: u16 = 4;
const FRAMES: u32 = 4;
const FRAME_MS: u16 = 200;
const VIDEO_MS: u64 = FRAMES as u64 * FRAME_MS as u64;
/// How long to wait for anything to happen before declaring the player hung.
const PATIENCE: Duration = Duration::from_secs(15);

fn have_script() -> bool {
	Command::new("script")
		.arg("--version")
		.output()
		.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("util-linux"))
}

/// A video of four different frames, 200 ms each, written to the target directory once.
/// The tests run in parallel, so rewriting it per test could let a player read a half-written file.
fn video_file() -> &'static PathBuf {
	static FILE: OnceLock<PathBuf> = OnceLock::new();
	FILE.get_or_init(|| {
		let palette: Vec<Rgb> = (0..4u8).map(|i| Rgb::new(40 + i * 60, 200 - i * 50, 90)).collect();
		let mut writer = Writer::new(Mode::HalfBlock, COLS, ROWS, palette, FRAME_MS).unwrap();
		for frame in 0..FRAMES {
			let cells: Vec<Cell> = (0..COLS as u32 * ROWS as u32)
				.map(|i| Cell { glyph: 1, fg: ((i + frame) % 4) as u8, bg: ((i + 2 * frame + 1) % 4) as u8 })
				.collect();
			writer.push_frame(&cells, 0).unwrap();
		}
		let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("player-test.cvid");
		std::fs::write(&path, writer.finish()).unwrap();
		path
	})
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
	haystack.windows(needle.len()).filter(|w| *w == needle).count()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
	count(haystack, needle) > 0
}

/// Whether the output moves the cursor to an absolute position (`ESC [ row ; col H`).
fn has_absolute_move(out: &[u8]) -> bool {
	out.windows(2).enumerate().any(|(i, w)| {
		w == b"\x1b[" && {
			let rest = &out[i + 2..];
			let digits = rest.iter().take_while(|b| b.is_ascii_digit() || **b == b';').count();
			digits > 0 && rest.get(digits) == Some(&b'H')
		}
	})
}

/// A running player inside a pty of a given size.
struct Session {
	child: Child,
	stdin: ChildStdin,
	out: Arc<Mutex<Vec<u8>>>,
}

impl Session {
	fn start(rows: u16, cols: u16, args: &[&str]) -> Session {
		let file = video_file();
		let player = format!("'{}' play '{}' --colors truecolor {}", env!("CARGO_BIN_EXE_clivid"), file.display(), args.join(" "));
		let mut child = Command::new("script")
			.args(["-qec", &format!("stty rows {rows} cols {cols}; exec {player}"), "/dev/null"])
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.stderr(Stdio::null())
			.spawn()
			.unwrap();
		let stdin = child.stdin.take().unwrap();
		let mut stdout = child.stdout.take().unwrap();
		let out = Arc::new(Mutex::new(Vec::new()));
		let sink = Arc::clone(&out);
		thread::spawn(move || {
			let mut buf = [0u8; 4096];
			while let Ok(n) = stdout.read(&mut buf) {
				if n == 0 {
					break;
				}
				sink.lock().unwrap().extend_from_slice(&buf[..n]);
			}
		});
		Session { child, stdin, out }
	}

	fn output(&self) -> Vec<u8> {
		self.out.lock().unwrap().clone()
	}

	/// Wait until the output contains `needle`, as the point from which to time things.
	fn wait_for(&self, needle: &[u8]) -> Instant {
		let start = Instant::now();
		while start.elapsed() < PATIENCE {
			if contains(&self.output(), needle) {
				return Instant::now();
			}
			thread::sleep(Duration::from_millis(5));
		}
		panic!("never saw {needle:?}; output so far: {:?}", String::from_utf8_lossy(&self.output()));
	}

	fn press(&mut self, keys: &str) {
		self.stdin.write_all(keys.as_bytes()).unwrap();
		self.stdin.flush().unwrap();
	}

	/// Wait for the player to exit. Returns what it wrote and when it ended.
	fn finish(mut self) -> (Vec<u8>, Instant) {
		let start = Instant::now();
		let status = loop {
			if let Some(status) = self.child.try_wait().unwrap() {
				break status;
			}
			if start.elapsed() > PATIENCE {
				let _ = self.child.kill();
				panic!("the player did not exit; output: {:?}", String::from_utf8_lossy(&self.output()));
			}
			thread::sleep(Duration::from_millis(5));
		};
		let ended = Instant::now();
		// The reader thread may still be draining the last bytes.
		thread::sleep(Duration::from_millis(50));
		assert!(status.success(), "exit status {status}; output: {:?}", String::from_utf8_lossy(&self.output()));
		(self.output(), ended)
	}
}

macro_rules! need_script {
	() => {
		if !have_script() {
			eprintln!("skipping: needs `script` from util-linux");
			return;
		}
	};
}

#[test]
fn plays_through_and_exits_by_itself() {
	need_script!();
	let session = Session::start(40, 100, &["--loops", "1"]);
	let began = session.wait_for(ALT_ON);
	let (out, ended) = session.finish();

	// It ran for about as long as the video, not instantly and not forever.
	let took = ended.duration_since(began);
	assert!(took >= Duration::from_millis(VIDEO_MS * 6 / 10), "ended after {took:?}");
	assert!(took < Duration::from_millis(VIDEO_MS) + Duration::from_secs(5), "ended after {took:?}");

	assert_eq!(count(&out, ALT_ON), 1);
	assert_eq!(count(&out, ALT_OFF), 1);
	assert!(out.ends_with(&[CURSOR_SHOW, ALT_OFF].concat()), "the terminal is not restored at the end");
	assert!(contains(&out, CURSOR_HIDE));
	// Every frame differs from the last, so each is drawn once (a slow machine may skip some).
	let drawn = count(&out, FRAME_START);
	assert!((2..=FRAMES as usize).contains(&drawn), "drew {drawn} frames");
	assert!(contains(&out, "\u{2580}".as_bytes()), "no half block drawn");
	assert!(contains(&out, b"\x1b[38;2;"), "no truecolor foreground");
}

#[test]
fn q_quits_early_and_restores_the_terminal() {
	need_script!();
	let mut session = Session::start(40, 100, &[]);
	let began = session.wait_for(ALT_ON);
	thread::sleep(Duration::from_millis(100));
	session.press("q");
	let (out, ended) = session.finish();

	// The video loops forever, so only the key can have ended it.
	assert!(ended.duration_since(began) < Duration::from_secs(5));
	assert!(out.ends_with(&[CURSOR_SHOW, ALT_OFF].concat()));
}

#[test]
fn a_pause_is_not_played_back_afterwards() {
	need_script!();
	let mut session = Session::start(40, 100, &["--loops", "1"]);
	let began = session.wait_for(ALT_ON);
	thread::sleep(Duration::from_millis(300));
	session.press(" ");
	let paused_at = Instant::now();
	thread::sleep(Duration::from_millis(1500));
	let frames_while_paused = count(&session.output(), FRAME_START);
	thread::sleep(Duration::from_millis(500));
	assert_eq!(count(&session.output(), FRAME_START), frames_while_paused, "frames were drawn while paused");
	session.press(" ");
	let resumed_at = Instant::now();
	let (_, ended) = session.finish();

	// The pause stretched the run by about its length...
	assert!(ended.duration_since(began) >= Duration::from_millis(2000), "ran {:?} in all", ended.duration_since(began));
	assert!(resumed_at.duration_since(paused_at) >= Duration::from_millis(2000));
	// ...and afterwards the rest of the video played at normal speed. If the paused time were
	// counted, the playback would end at once; about 500 ms of video was left.
	let after = ended.duration_since(resumed_at);
	assert!(after >= Duration::from_millis(250), "finished {after:?} after resuming");
	assert!(after < Duration::from_millis(500) + Duration::from_secs(3), "finished {after:?} after resuming");
}

#[test]
fn inline_playback_stays_off_the_alternate_screen() {
	need_script!();
	let session = Session::start(40, 100, &["--loops", "1", "--inline"]);
	session.wait_for(CURSOR_HIDE);
	let (out, _) = session.finish();

	assert!(!contains(&out, b"\x1b[?1049"), "used the alternate screen");
	assert!(!contains(&out, b"\x1b[2J"), "cleared the screen");
	assert!(!has_absolute_move(&out), "moved to an absolute position");
	assert!(contains(&out, format!("\x1b[{ROWS}A").as_bytes()), "did not move back up to the picture");
	assert!(contains(&out, format!("\x1b[{ROWS}B").as_bytes()), "did not move below the picture at the end");
	assert!(contains(&out, "\u{2580}".as_bytes()));
	assert!(out.ends_with(CURSOR_SHOW), "the cursor is not shown again");
}

#[test]
fn a_small_terminal_is_reported_instead_of_drawn() {
	need_script!();
	let mut session = Session::start(2, 5, &[]);
	session.wait_for(b"terminal too small");
	session.press("q");
	let (out, _) = session.finish();

	let text = String::from_utf8_lossy(&out);
	assert!(text.contains(&format!("terminal too small: need {COLS}x{ROWS}, have 5x2")), "{text:?}");
	assert!(!contains(&out, "\u{2580}".as_bytes()), "drew the picture anyway");
}
