//! Time-driven playback state, independent of any UI toolkit.
//!
//! Call [`Playback::tick`] with the time since the last call, then draw
//! [`Playback::decoder`]'s cells (for example through a [`crate::Painter`]).

use crate::format::{Decoder, FrameCursor};
use crate::{Frame, Result, Video};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Playback {
	decoder: Decoder,
	cursor: FrameCursor,
	index: usize,
	/// How long the current frame is shown for.
	delay: Duration,
	/// Time spent on the current frame so far.
	elapsed: Duration,
	loops_done: u32,
	loop_limit: u16,
	paused: bool,
	finished: bool,
}

/// How far past the current frame's time a looping playback will catch up in one tick.
const MAX_CATCH_UP: Duration = Duration::from_millis(500);

/// How long a frame is shown. A zero delay would let a tick (or a player loop) spin forever.
pub(crate) fn frame_delay(frame: &Frame<'_>) -> Duration {
	Duration::from_millis(frame.delay_ms.max(1) as u64)
}

impl Playback {
	/// Start at the first frame, which is applied immediately.
	pub fn new(video: &Video<'_>) -> Result<Self> {
		let mut playback = Playback {
			decoder: video.decoder(),
			cursor: video.frames().cursor(),
			index: 0,
			delay: Duration::from_millis(1),
			elapsed: Duration::ZERO,
			loops_done: 0,
			loop_limit: video.header().loop_count,
			paused: false,
			finished: video.header().frame_count == 0,
		};
		if !playback.finished {
			playback.restart(video)?;
		}
		Ok(playback)
	}

	/// Go back to the first frame and play again from the start.
	pub fn restart(&mut self, video: &Video<'_>) -> Result<()> {
		let mut frames = video.frames();
		let Some(first) = frames.next() else {
			self.finished = true;
			return Ok(());
		};
		let first = first?;
		self.decoder.apply(&first)?;
		self.cursor = frames.cursor();
		self.index = 0;
		self.delay = frame_delay(&first);
		self.elapsed = Duration::ZERO;
		self.loops_done = 0;
		self.finished = false;
		Ok(())
	}

	/// Advance by `dt`, showing as many frames as that time covers. Returns whether
	/// the picture changed. A paused or finished playback does nothing.
	///
	/// A video that loops forever never runs out of frames to catch up on, so a very
	/// large `dt` (the app was suspended, say) is cut down to half a second of catch-up
	/// instead of decoding every frame it covers. Videos with a loop count are not cut.
	pub fn tick(&mut self, video: &Video<'_>, dt: Duration) -> Result<bool> {
		if self.paused || self.finished {
			return Ok(false);
		}
		self.elapsed += dt;
		if self.loop_limit == 0 {
			self.elapsed = self.elapsed.min(self.delay + MAX_CATCH_UP);
		}
		let mut advanced = false;
		while self.elapsed >= self.delay && !self.finished {
			self.elapsed -= self.delay;
			advanced |= self.advance(video)?;
		}
		Ok(advanced)
	}

	fn advance(&mut self, video: &Video<'_>) -> Result<bool> {
		let mut frames = video.frames_from(self.cursor);
		if let Some(frame) = frames.next() {
			let frame = frame?;
			self.decoder.apply(&frame)?;
			self.cursor = frames.cursor();
			self.index += 1;
			self.delay = frame_delay(&frame);
			return Ok(true);
		}

		// Reached the end of the video.
		self.loops_done += 1;
		if self.loop_limit != 0 && self.loops_done >= self.loop_limit as u32 {
			self.finished = true;
			self.elapsed = Duration::ZERO;
			return Ok(false);
		}
		let loops_done = self.loops_done;
		let elapsed = self.elapsed;
		self.restart(video)?;
		self.loops_done = loops_done;
		self.elapsed = elapsed;
		Ok(true)
	}

	/// The cell grid for the frame currently showing.
	pub fn decoder(&self) -> &Decoder {
		&self.decoder
	}

	/// Zero-based index of the frame currently showing.
	pub fn frame_index(&self) -> usize {
		self.index
	}

	/// True once the last loop has played; the last frame stays on screen.
	pub fn is_finished(&self) -> bool {
		self.finished
	}

	pub fn is_paused(&self) -> bool {
		self.paused
	}

	pub fn set_paused(&mut self, paused: bool) {
		self.paused = paused;
	}

	/// Override the number of times to play (0 = forever); defaults to the file's setting.
	pub fn set_loops(&mut self, loops: u16) {
		self.loop_limit = loops;
	}
}
