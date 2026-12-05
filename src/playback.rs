//! Time-driven playback state, independent of any UI toolkit.
//!
//! Call [`Playback::tick`] with the time since the last call, then draw
//! [`Playback::decoder`]'s cells (for example through a [`crate::Painter`]).
//!
//! Playback can be adjusted without touching the file: [`PlaybackOptions`] picks a range of
//! the video to play, a speed, a loop count and a limit on how often the picture changes.
//! [`Playback::seek`] jumps to a time using the file's key frames.
//!
//! All times named `position`, `start` and `duration` are on the video's own timeline (the
//! sum of its frame delays at normal speed), not wall-clock time. Speed only changes how
//! much of that timeline each tick covers.

use crate::format::{Decoder, FrameCursor, FrameKind};
use crate::{Cell, Error, Frame, Result, Video};
use std::time::Duration;

/// Settings that override what the file says, or how fast it plays.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PlaybackOptions {
	/// Number of times to play the range (0 = forever); `None` uses the file's setting.
	pub loops: Option<u16>,
	/// Where the range to play begins.
	pub start: Duration,
	/// Length of the range; `None` plays to the end of the video. A range that runs past
	/// the end is cut there.
	pub duration: Option<Duration>,
	/// 1.0 is normal speed, 2.0 twice as fast. Must be finite and positive.
	pub speed: f64,
	/// Report a changed picture at most this many times per second of wall-clock time.
	/// Frames are still decoded on schedule, so timing stays right; only drawing is
	/// throttled. For slow terminals.
	pub max_fps: Option<f64>,
}

impl PlaybackOptions {
	setters! {
		some loops: u16,
		set start: Duration,
		some duration: Duration,
		set speed: f64,
		some max_fps: f64,
	}
}

impl Default for PlaybackOptions {
	fn default() -> Self {
		Self { loops: None, start: Duration::ZERO, duration: None, speed: 1.0, max_fps: None }
	}
}

/// Where in the video a playback is: the frame showing and how far into it we are.
#[derive(Clone, Copy, Debug)]
struct Spot {
	/// Where to read the frame after the current one.
	cursor: FrameCursor,
	index: usize,
	/// Video time at which the current frame starts.
	frame_start: Duration,
	/// The current frame's full delay.
	frame_len: Duration,
	/// Video time spent in the current frame so far.
	elapsed: Duration,
}

/// Plays a video over time: it decides which frame is showing and keeps the cell grid current.
#[derive(Clone, Debug)]
pub struct Playback {
	decoder: Decoder,
	at: Spot,
	/// The state at the start of the range, restored at the start of every loop.
	anchor: Spot,
	anchor_cells: Vec<Cell>,
	/// Length of the whole video.
	total: Duration,
	range_start: Duration,
	range_end: Duration,
	loops_done: u32,
	loop_limit: u16,
	paused: bool,
	finished: bool,
	speed: f64,
	redraw_interval: Option<Duration>,
	/// Wall-clock time since a change was last reported by `tick`.
	since_redraw: Duration,
	/// The picture changed but `tick` has not reported it yet (because of `max_fps`).
	pending: bool,
}

/// How far past the current frame's time a looping playback will catch up in one tick.
const MAX_CATCH_UP: Duration = Duration::from_millis(500);

/// How long a frame is shown. A zero delay would let a tick (or a player loop) spin forever.
pub(crate) fn frame_delay(frame: &Frame<'_>) -> Duration {
	Duration::from_millis(frame.delay_ms.max(1) as u64)
}

/// `d * factor`, saturating instead of panicking on overflow.
fn scaled(d: Duration, factor: f64) -> Duration {
	Duration::try_from_secs_f64(d.as_secs_f64() * factor).unwrap_or(Duration::MAX)
}

fn check_positive(value: f64, what: &'static str) -> Result<()> {
	if value.is_finite() && value > 0.0 { Ok(()) } else { Err(Error::InvalidOption(what)) }
}

impl Playback {
	/// Play the whole video as the file says, starting at the first frame.
	pub fn new(video: &Video<'_>) -> Result<Self> {
		Self::with_options(video, &PlaybackOptions::default())
	}

	/// Start at the beginning of the range in `opts`, with its first frame applied.
	///
	/// Fails if an option is out of range, for example a start at or past the end of the video.
	pub fn with_options(video: &Video<'_>, opts: &PlaybackOptions) -> Result<Self> {
		let header = video.header();
		// Frame headers are cheap to walk; this also catches a truncated file up front.
		let mut total = Duration::ZERO;
		for frame in video.frames() {
			total += frame_delay(&frame?);
		}
		let spot = Spot {
			cursor: video.frames().cursor(),
			index: 0,
			frame_start: Duration::ZERO,
			frame_len: Duration::from_millis(1),
			elapsed: Duration::ZERO,
		};
		let mut playback = Playback {
			decoder: video.decoder(),
			at: spot,
			anchor: spot,
			anchor_cells: Vec::new(),
			total,
			range_start: Duration::ZERO,
			range_end: total,
			loops_done: 0,
			loop_limit: opts.loops.unwrap_or(header.loop_count),
			paused: false,
			finished: header.frame_count == 0,
			speed: 1.0,
			redraw_interval: None,
			since_redraw: Duration::MAX,
			pending: false,
		};
		playback.set_speed(opts.speed)?;
		playback.set_max_fps(opts.max_fps)?;
		if !playback.finished {
			playback.set_range(video, opts.start, opts.duration)?;
		}
		Ok(playback)
	}

	/// Play only `duration` of the video from `start` (to the end if `None`), and go to its
	/// first frame. Loops repeat this range. The picture changes completely, so redraw it all.
	pub fn set_range(&mut self, video: &Video<'_>, start: Duration, duration: Option<Duration>) -> Result<()> {
		if self.total.is_zero() {
			return Ok(());
		}
		if start >= self.total {
			return Err(Error::InvalidOption("the start is past the end of the video"));
		}
		let end = match duration {
			Some(d) => self.total.min(start.saturating_add(d)),
			None => self.total,
		};
		if end - start < Duration::from_millis(1) {
			return Err(Error::InvalidOption("the range is shorter than a millisecond"));
		}
		self.range_start = start;
		self.range_end = end;
		self.seek_to(video, start, &mut |_| {})?;
		self.anchor = self.at;
		self.anchor_cells = self.decoder.cells().to_vec();
		self.loops_done = 0;
		self.pending = false;
		Ok(())
	}

	/// The part of the video that is played, as (start, end) on the video's timeline.
	pub fn range(&self) -> (Duration, Duration) {
		(self.range_start, self.range_end)
	}

	/// Go back to the start of the range and play again from the start.
	pub fn restart(&mut self) {
		self.restart_with(|_| {});
	}

	/// Like [`restart`](Self::restart), calling `changed(index)` for each cell that differs.
	pub fn restart_with(&mut self, mut changed: impl FnMut(usize)) {
		if self.total.is_zero() {
			return;
		}
		self.restore_anchor(&mut changed);
		self.loops_done = 0;
		self.finished = false;
	}

	fn restore_anchor(&mut self, changed: &mut impl FnMut(usize)) {
		self.decoder.restore(&self.anchor_cells, &mut *changed);
		self.at = self.anchor;
	}

	/// How long the current frame is shown for, counted from its start: its delay, or
	/// less if the range ends inside it.
	fn limit(&self) -> Duration {
		self.at.frame_len.min(self.range_end.saturating_sub(self.at.frame_start))
	}

	/// Advance by `dt` of wall-clock time, showing as many frames as that covers at the
	/// current speed. Returns whether the picture changed (see [`set_max_fps`](Self::set_max_fps)
	/// for how that can be rate-limited). A paused playback does nothing.
	///
	/// A video that loops forever never runs out of frames to catch up on, so a very
	/// large `dt` (the app was suspended, say) is cut down to half a second of catch-up
	/// instead of decoding every frame it covers. Videos with a loop count are not cut.
	pub fn tick(&mut self, video: &Video<'_>, dt: Duration) -> Result<bool> {
		self.tick_with(video, dt, |_| {})
	}

	/// Like [`tick`](Self::tick), calling `changed(index)` for each cell whose value changed,
	/// which may be several times per cell when a tick covers several frames. The callback
	/// fires when frames are decoded, even when `tick` itself returns false because of
	/// `max_fps`, so collect the indices and draw them when `tick` returns true.
	pub fn tick_with(&mut self, video: &Video<'_>, dt: Duration, mut changed: impl FnMut(usize)) -> Result<bool> {
		if self.paused {
			return Ok(false);
		}
		self.since_redraw = self.since_redraw.saturating_add(dt);
		if !self.finished {
			self.at.elapsed = self.at.elapsed.saturating_add(scaled(dt, self.speed));
			if self.loop_limit == 0 {
				self.at.elapsed = self.at.elapsed.min(self.limit() + MAX_CATCH_UP);
			}
			while self.at.elapsed >= self.limit() && !self.finished {
				self.at.elapsed -= self.limit();
				self.pending |= self.advance(video, &mut changed)?;
			}
		}

		let due = self.pending && self.redraw_interval.is_none_or(|interval| self.since_redraw >= interval);
		if due {
			self.pending = false;
			self.since_redraw = Duration::ZERO;
		}
		Ok(due)
	}

	/// Move on from the current frame, whose time is up. Returns whether the picture changed.
	fn advance(&mut self, video: &Video<'_>, changed: &mut impl FnMut(usize)) -> Result<bool> {
		let last_in_range = self.at.frame_start + self.at.frame_len >= self.range_end;
		if !last_in_range {
			let mut frames = video.frames_from(self.at.cursor);
			if let Some(frame) = frames.next() {
				let frame = frame?;
				self.decoder.apply_with(&frame, &mut *changed)?;
				self.at = Spot {
					cursor: frames.cursor(),
					index: self.at.index + 1,
					frame_start: self.at.frame_start + self.at.frame_len,
					frame_len: frame_delay(&frame),
					elapsed: self.at.elapsed,
				};
				return Ok(true);
			}
		}

		// Reached the end of the range.
		self.loops_done += 1;
		if self.loop_limit != 0 && self.loops_done >= self.loop_limit as u32 {
			self.finished = true;
			self.at.elapsed = Duration::ZERO;
			return Ok(false);
		}
		let leftover = self.at.elapsed;
		self.restore_anchor(changed);
		self.at.elapsed += leftover;
		Ok(true)
	}

	/// Jump to `position` on the video's timeline, clamped into the range. Playback
	/// continues from there, and a finished playback resumes.
	///
	/// This decodes from the nearest key frame at or before the position, so it costs at
	/// most one key-frame interval of frames.
	pub fn seek(&mut self, video: &Video<'_>, position: Duration) -> Result<()> {
		self.seek_with(video, position, |_| {})
	}

	/// Like [`seek`](Self::seek), calling `changed(index)` for each cell that differs.
	pub fn seek_with(&mut self, video: &Video<'_>, position: Duration, mut changed: impl FnMut(usize)) -> Result<()> {
		if self.total.is_zero() {
			return Ok(());
		}
		self.seek_to(video, position, &mut changed)
	}

	fn seek_to(&mut self, video: &Video<'_>, position: Duration, changed: &mut impl FnMut(usize)) -> Result<()> {
		let last = self.range_end.saturating_sub(Duration::from_millis(1)).max(self.range_start);
		let position = position.clamp(self.range_start, last);

		// Find the frame showing at `position` and the key frame it builds on.
		let mut frames = video.frames();
		let mut key = None;
		let (mut index, mut start) = (0usize, Duration::ZERO);
		let (target, target_start, target_len) = loop {
			let cursor = frames.cursor();
			let Some(frame) = frames.next() else {
				return Err(Error::Corrupt("seek target is past the last frame"));
			};
			let frame = frame?;
			let len = frame_delay(&frame);
			if frame.kind == FrameKind::Key {
				key = Some((cursor, index));
			}
			if start + len > position {
				break (index, start, len);
			}
			start += len;
			index += 1;
		};
		let Some((key_cursor, key_index)) = key else {
			return Err(Error::Corrupt("no key frame to seek from"));
		};

		let mut frames = video.frames_from(key_cursor);
		for _ in key_index..=target {
			let frame = frames.next().ok_or(Error::Truncated)??;
			self.decoder.apply_with(&frame, &mut *changed)?;
		}
		self.at = Spot {
			cursor: frames.cursor(),
			index: target,
			frame_start: target_start,
			frame_len: target_len,
			elapsed: position - target_start,
		};
		self.finished = false;
		Ok(())
	}

	/// The cell grid for the frame currently showing.
	pub fn decoder(&self) -> &Decoder {
		&self.decoder
	}

	/// Zero-based index of the frame currently showing.
	pub fn frame_index(&self) -> usize {
		self.at.index
	}

	/// Where playback is on the video's timeline. Once finished, this is the end of the range.
	pub fn position(&self) -> Duration {
		if self.finished { self.range_end } else { (self.at.frame_start + self.at.elapsed).min(self.range_end) }
	}

	/// Length of the whole video at normal speed (not just the range).
	pub fn duration(&self) -> Duration {
		self.total
	}

	/// How long to wait, in wall-clock time, before [`tick`](Self::tick) would next report a
	/// change; useful as an event-poll timeout. `None` when paused or when nothing more will happen.
	pub fn until_next_change(&self) -> Option<Duration> {
		if self.paused || (self.finished && !self.pending) {
			return None;
		}
		let frame = if self.pending || self.finished {
			Duration::ZERO
		} else {
			scaled(self.limit().saturating_sub(self.at.elapsed), 1.0 / self.speed)
		};
		let throttle = self.redraw_interval.map_or(Duration::ZERO, |interval| interval.saturating_sub(self.since_redraw));
		Some(frame.max(throttle))
	}

	/// True once the last loop has played; the last frame stays on screen.
	pub fn is_finished(&self) -> bool {
		self.finished
	}

	/// Whether time is held. A paused playback ignores the time passed to `tick`.
	pub fn is_paused(&self) -> bool {
		self.paused
	}

	/// Pause or resume.
	pub fn set_paused(&mut self, paused: bool) {
		self.paused = paused;
	}

	/// Override the number of times to play (0 = forever); defaults to the file's setting.
	pub fn set_loops(&mut self, loops: u16) {
		self.loop_limit = loops;
	}

	/// The speed factor; 1.0 is normal.
	pub fn speed(&self) -> f64 {
		self.speed
	}

	/// Play `speed` times as fast (0.5 is half speed). Must be finite and positive.
	pub fn set_speed(&mut self, speed: f64) -> Result<()> {
		check_positive(speed, "speed must be a positive number")?;
		self.speed = speed;
		Ok(())
	}

	/// Report a changed picture at most `fps` times per second of wall-clock time, or without
	/// a limit for `None`. See [`PlaybackOptions::max_fps`].
	pub fn set_max_fps(&mut self, fps: Option<f64>) -> Result<()> {
		self.redraw_interval = match fps {
			Some(fps) => {
				check_positive(fps, "max fps must be a positive number")?;
				Some(scaled(Duration::from_secs(1), 1.0 / fps))
			}
			None => None,
		};
		Ok(())
	}
}
