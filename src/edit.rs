//! Editing an existing video: trim, retime, crop and rewrite it.
//!
//! A [`Clip`] holds every frame as a full cell grid, so edits don't have to reason about
//! key and delta frames. Build one with [`Clip::from_video`], change it, and turn it back
//! into file bytes with [`Clip::to_bytes`], which chooses key frames again.
//!
//! Changing the size of a clip needs image scaling, so it is `encode::resize` (behind the
//! `encode` feature), not a method here.

use crate::format::DEFAULT_ZSTD_LEVEL;
use crate::{Cell, Compression, Error, Mode, Result, Rgb, Video, Writer};
use std::time::Duration;

/// One frame of a [`Clip`]: a full grid of cells and how long to show it.
///
/// The fields are public so that edits can change them in place. A frame in a clip must have
/// exactly `cols * rows` cells; [`Clip::to_bytes`] rejects one that does not.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClipFrame {
	/// Row-major cells, `cols * rows` of them.
	pub cells: Vec<Cell>,
	/// Never 0. A `u32` so that retiming and merging cannot overflow the file's `u16` delay;
	/// [`Clip::to_bytes`] splits longer delays.
	pub delay_ms: u32,
}

impl ClipFrame {
	/// A frame showing `cells` for `delay_ms` (raised to 1 if it is 0).
	pub fn new(cells: Vec<Cell>, delay_ms: u32) -> Self {
		ClipFrame { cells, delay_ms: delay_ms.max(1) }
	}
}

/// A video decoded into owned, fully expanded frames.
///
/// The fields are public so that edits can change them in place, but they have to stay
/// consistent: every frame has `cols * rows` cells and the palette has at most 256 entries.
/// [`Clip::to_bytes`] reports a clip that breaks this.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Clip {
	/// The render mode of the cells.
	pub mode: Mode,
	/// Width in cells.
	pub cols: u16,
	/// Height in cells.
	pub rows: u16,
	/// The colors that cell indices refer to.
	pub palette: Vec<Rgb>,
	/// Times to play; 0 means forever.
	pub loop_count: u16,
	/// Delay in milliseconds for frames that are stored without one.
	pub default_delay_ms: u16,
	/// The frames, in playing order.
	pub frames: Vec<ClipFrame>,
}

/// How [`Clip::to_bytes`] stores the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteOptions {
	/// Frames between forced key frames.
	pub keyframe_interval: u32,
	/// How to compress the frame data. LZ4 needs the `lz4` feature and zstd the `zstd-write` feature.
	pub compression: Compression,
	/// The zstd level, 1 to 22. It only matters with [`Compression::Zstd`].
	pub zstd_level: i32,
}

impl WriteOptions {
	setters! {
		set keyframe_interval: u32,
		set compression: Compression,
		set zstd_level: i32,
	}
}

impl Default for WriteOptions {
	fn default() -> Self {
		Self { keyframe_interval: 60, compression: Compression::None, zstd_level: DEFAULT_ZSTD_LEVEL }
	}
}

impl Clip {
	/// An empty clip of the given size, to fill with [`ClipFrame`]s. It loops forever and has
	/// a default delay of 100 ms.
	pub fn new(mode: Mode, cols: u16, rows: u16, palette: Vec<Rgb>) -> Self {
		Clip { mode, cols, rows, palette, loop_count: 0, default_delay_ms: 100, frames: Vec::new() }
	}

	/// Decode every frame of a video.
	pub fn from_video(video: &Video<'_>) -> Result<Self> {
		let header = video.header();
		let mut decoder = video.decoder();
		let mut frames = Vec::with_capacity(header.frame_count as usize);
		for frame in video.frames() {
			let frame = frame?;
			decoder.apply(&frame)?;
			frames.push(ClipFrame { cells: decoder.cells().to_vec(), delay_ms: u32::from(frame.delay_ms).max(1) });
		}
		Ok(Clip {
			mode: header.mode,
			cols: header.cols,
			rows: header.rows,
			palette: video.palette().collect(),
			loop_count: header.loop_count,
			default_delay_ms: header.default_delay_ms,
			frames,
		})
	}

	/// Total playing time of one pass.
	pub fn duration(&self) -> Duration {
		Duration::from_millis(self.total_ms())
	}

	fn total_ms(&self) -> u64 {
		self.frames.iter().map(|f| u64::from(f.delay_ms)).sum()
	}

	/// Keep the part of the timeline from `start` up to `end` (to the end if `None`).
	///
	/// A frame that straddles a boundary is kept with its delay shortened to the part inside.
	/// Delays are whole milliseconds, so the boundaries are truncated to them.
	pub fn trim_time(&mut self, start: Duration, end: Option<Duration>) -> Result<()> {
		let millis = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
		let start_ms = millis(start);
		let end = end.map_or(u64::MAX, millis);
		let mut t = 0u64;
		let mut kept = Vec::new();
		for mut frame in std::mem::take(&mut self.frames) {
			let (from, to) = (t, t + u64::from(frame.delay_ms));
			t = to;
			let inside = to.min(end).saturating_sub(from.max(start_ms));
			if inside > 0 {
				// `inside` is at most the original u32 delay.
				frame.delay_ms = inside as u32;
				kept.push(frame);
			}
		}
		if kept.is_empty() {
			return Err(Error::InvalidOption("the time range contains no frames"));
		}
		self.frames = kept;
		Ok(())
	}

	/// Keep `count` frames (to the end if `None`) starting at frame index `start`.
	pub fn trim_frames(&mut self, start: usize, count: Option<usize>) -> Result<()> {
		if start >= self.frames.len() || count == Some(0) {
			return Err(Error::InvalidOption("the frame range contains no frames"));
		}
		self.frames.drain(..start);
		if let Some(count) = count {
			self.frames.truncate(count);
		}
		Ok(())
	}

	/// Play `factor` times as fast (below 1 is slower) by scaling every delay.
	pub fn speed(&mut self, factor: f64) -> Result<()> {
		if !(factor.is_finite() && factor > 0.0) {
			return Err(Error::InvalidOption("speed must be a positive number"));
		}
		let scale = |ms: u32| ((f64::from(ms) / factor).round().clamp(1.0, f64::from(u32::MAX)) as u32).max(1);
		for frame in &mut self.frames {
			frame.delay_ms = scale(frame.delay_ms);
		}
		self.default_delay_ms = scale(u32::from(self.default_delay_ms)).min(u32::from(u16::MAX)) as u16;
		Ok(())
	}

	/// Drop frames so that no more than about `fps` are shown per second, keeping the total
	/// duration. A frame is kept when it is on screen at one of the sampling ticks (every
	/// `1000 / fps` ms, starting at 0); the time of dropped frames goes to the frame before them.
	pub fn limit_fps(&mut self, fps: f64) -> Result<()> {
		if !(fps.is_finite() && fps > 0.0) {
			return Err(Error::InvalidOption("fps must be a positive number"));
		}
		const EPS: f64 = 1e-9;
		let interval = 1000.0 / fps;
		let total = self.total_ms();

		// Start time of each kept frame.
		let mut starts = Vec::new();
		let mut kept = Vec::new();
		let mut t = 0u64;
		for (i, frame) in std::mem::take(&mut self.frames).into_iter().enumerate() {
			let end = t + u64::from(frame.delay_ms);
			let first_tick = (t as f64 / interval - EPS).ceil().max(0.0);
			if i == 0 || first_tick * interval < end as f64 - EPS {
				starts.push(t);
				kept.push(frame);
			}
			t = end;
		}
		for (n, frame) in kept.iter_mut().enumerate() {
			let next = starts.get(n + 1).copied().unwrap_or(total);
			frame.delay_ms = (next - starts[n]) as u32;
		}
		self.frames = kept;
		Ok(())
	}

	/// Keep the `cols` x `rows` block of cells whose top-left cell is (`x`, `y`).
	pub fn crop(&mut self, x: u16, y: u16, cols: u16, rows: u16) -> Result<()> {
		if cols == 0 || rows == 0 {
			return Err(Error::InvalidOption("the crop area is empty"));
		}
		if u32::from(x) + u32::from(cols) > u32::from(self.cols) || u32::from(y) + u32::from(rows) > u32::from(self.rows) {
			return Err(Error::InvalidOption("the crop area extends past the video"));
		}
		let (x, y, cols, rows) = (usize::from(x), usize::from(y), usize::from(cols), usize::from(rows));
		let stride = usize::from(self.cols);
		for frame in &mut self.frames {
			let mut cells = Vec::with_capacity(cols * rows);
			for row in y..y + rows {
				cells.extend_from_slice(&frame.cells[row * stride + x..row * stride + x + cols]);
			}
			frame.cells = cells;
		}
		self.cols = cols as u16;
		self.rows = rows as u16;
		Ok(())
	}

	/// Remove palette entries no cell uses and renumber the cells to match.
	pub fn compact_palette(&mut self) {
		let (palette, remap) = self.compacted_palette();
		for cell in self.frames.iter_mut().flat_map(|f| f.cells.iter_mut()) {
			cell.fg = remap[usize::from(cell.fg)];
			cell.bg = remap[usize::from(cell.bg)];
		}
		self.palette = palette;
	}

	/// The palette without unused entries, and the new index of every old one.
	fn compacted_palette(&self) -> (Vec<Rgb>, [u8; 256]) {
		let mut used = [false; 256];
		for cell in self.frames.iter().flat_map(|f| &f.cells) {
			used[usize::from(cell.fg)] = true;
			used[usize::from(cell.bg)] = true;
		}
		let mut remap = [0u8; 256];
		let mut palette = Vec::new();
		for (old, color) in self.palette.iter().enumerate() {
			if used[old] {
				remap[old] = palette.len() as u8;
				palette.push(*color);
			}
		}
		(palette, remap)
	}

	/// Write the clip as a `.cvid` file, dropping unused palette entries.
	///
	/// A delay longer than the file can hold (65535 ms) is stored as the same frame repeated,
	/// which costs next to nothing since the repeats are empty deltas.
	pub fn to_bytes(&self, opts: &WriteOptions) -> Result<Vec<u8>> {
		if self.frames.is_empty() {
			return Err(Error::NoFrames);
		}
		let (palette, remap) = self.compacted_palette();
		let mut writer = Writer::new(self.mode, self.cols, self.rows, palette, self.default_delay_ms)?
			.keyframe_interval(opts.keyframe_interval)
			.loop_count(self.loop_count)
			.zstd_level(opts.zstd_level)
			.compression(opts.compression)?;

		let mut cells = Vec::new();
		for frame in &self.frames {
			cells.clear();
			cells.extend(frame.cells.iter().map(|c| Cell { glyph: c.glyph, fg: remap[usize::from(c.fg)], bg: remap[usize::from(c.bg)] }));
			let mut left = frame.delay_ms.max(1);
			while left > 0 {
				let part = left.min(u32::from(u16::MAX));
				writer.push_frame(&cells, part as u16)?;
				left -= part;
			}
		}
		Ok(writer.finish())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::FrameKind;

	/// A 3x2 half-block clip; frame `i` has every cell's foreground set to palette entry `i % 4`.
	fn clip(delays: &[u32]) -> Clip {
		let frames = delays
			.iter()
			.enumerate()
			.map(|(i, &delay_ms)| ClipFrame {
				cells: (0..6).map(|c| Cell { glyph: (c % 4) as u8, fg: (i % 4) as u8, bg: 3 }).collect(),
				delay_ms,
			})
			.collect();
		Clip {
			mode: Mode::HalfBlock,
			cols: 3,
			rows: 2,
			palette: (0..4).map(|i| Rgb::new(i * 10, 0, 0)).collect(),
			loop_count: 0,
			default_delay_ms: 100,
			frames,
		}
	}

	fn ms(n: u64) -> Duration {
		Duration::from_millis(n)
	}

	fn delays(c: &Clip) -> Vec<u32> {
		c.frames.iter().map(|f| f.delay_ms).collect()
	}

	#[test]
	fn video_round_trips_through_a_clip() {
		let original = clip(&[100, 50, 200, 70]);
		let bytes = original.to_bytes(&WriteOptions::default()).unwrap();
		let back = Clip::from_video(&Video::parse(&bytes).unwrap()).unwrap();
		assert_eq!(back, original);
	}

	#[test]
	fn trim_time_cuts_frames_that_straddle_the_range() {
		let mut c = clip(&[100, 100, 100, 100]);
		c.trim_time(ms(150), Some(ms(320))).unwrap();
		assert_eq!(delays(&c), [50, 100, 20]);
		assert_eq!(c.frames[0].cells, clip(&[1, 1]).frames[1].cells);

		let mut c = clip(&[100, 100]);
		c.trim_time(ms(100), None).unwrap();
		assert_eq!(delays(&c), [100]);

		let mut c = clip(&[100, 100]);
		assert!(c.trim_time(ms(500), None).is_err());
		assert!(c.trim_time(ms(50), Some(ms(50))).is_err());
	}

	#[test]
	fn trim_frames_keeps_the_requested_range() {
		let mut c = clip(&[1, 2, 3, 4, 5]);
		c.trim_frames(1, Some(3)).unwrap();
		assert_eq!(delays(&c), [2, 3, 4]);
		c.trim_frames(2, None).unwrap();
		assert_eq!(delays(&c), [4]);
		assert!(c.trim_frames(1, None).is_err());
		assert!(c.trim_frames(0, Some(0)).is_err());
	}

	#[test]
	fn speed_scales_delays_and_never_reaches_zero() {
		let mut c = clip(&[100, 3]);
		c.speed(2.0).unwrap();
		assert_eq!(delays(&c), [50, 2]);
		assert_eq!(c.default_delay_ms, 50);
		c.speed(100.0).unwrap();
		assert_eq!(delays(&c), [1, 1]);
		assert!(c.speed(0.0).is_err());
		assert!(c.speed(f64::NAN).is_err());
	}

	#[test]
	fn limit_fps_drops_frames_and_keeps_the_duration() {
		// Ten frames at 100 ms (10 fps) down to 5 fps: every other frame survives.
		let mut c = clip(&[100; 10]);
		c.limit_fps(5.0).unwrap();
		assert_eq!(delays(&c), [200; 5]);
		assert_eq!(c.frames[1].cells, clip(&[1, 1, 1]).frames[2].cells);

		// Ticks fall at 0, 100 and 200 ms, so frames 0, 1 and 4 are kept and frame 1
		// takes over the time of the short frames 2 and 3 after it.
		let mut c = clip(&[100, 10, 10, 80, 100]);
		c.limit_fps(10.0).unwrap();
		assert_eq!(c.duration(), ms(300));
		assert_eq!(delays(&c), [100, 100, 100]);
		let source = clip(&[100, 10, 10, 80, 100]);
		assert_eq!(c.frames[1].cells, source.frames[1].cells);
		assert_eq!(c.frames[2].cells, source.frames[4].cells);
	}

	#[test]
	fn limit_fps_above_the_source_rate_changes_nothing() {
		let mut c = clip(&[100, 40, 250, 33]);
		let before = c.clone();
		c.limit_fps(30.0).unwrap();
		assert_eq!(c, before);
		assert!(c.limit_fps(-1.0).is_err());
	}

	#[test]
	fn crop_selects_the_rectangle() {
		let mut c = clip(&[100, 100]);
		let before = c.clone();
		c.crop(1, 1, 2, 1).unwrap();
		assert_eq!((c.cols, c.rows), (2, 1));
		for (new, old) in c.frames.iter().zip(&before.frames) {
			assert_eq!(new.cells, old.cells[4..6]);
		}
	}

	#[test]
	fn crop_rejects_bad_rectangles() {
		let mut c = clip(&[100]);
		assert!(c.crop(0, 0, 0, 1).is_err());
		assert!(c.crop(0, 0, 1, 0).is_err());
		assert!(c.crop(2, 0, 2, 1).is_err());
		assert!(c.crop(0, 1, 1, 2).is_err());
		assert!(c.crop(u16::MAX, 0, u16::MAX, 1).is_err());
		assert_eq!((c.cols, c.rows), (3, 2));
	}

	#[test]
	fn compact_palette_renumbers_cells() {
		let mut c = clip(&[100]);
		// Only entries 0 (fg) and 3 (bg) are used by the single frame.
		c.compact_palette();
		assert_eq!(c.palette, [Rgb::new(0, 0, 0), Rgb::new(30, 0, 0)]);
		for cell in &c.frames[0].cells {
			assert_eq!((cell.fg, cell.bg), (0, 1));
		}
	}

	#[test]
	fn to_bytes_drops_unused_palette_entries() {
		let mut c = clip(&[100, 100]);
		c.trim_frames(0, Some(1)).unwrap();
		let bytes = c.to_bytes(&WriteOptions::default()).unwrap();
		assert_eq!(Video::parse(&bytes).unwrap().palette_len(), 2);
		// The clip itself is untouched.
		assert_eq!(c.palette.len(), 4);
	}

	#[test]
	fn long_delays_are_split_into_repeated_frames() {
		let c = clip(&[150_000, 20]);
		let bytes = c.to_bytes(&WriteOptions::default()).unwrap();
		let video = Video::parse(&bytes).unwrap();
		let frames: Vec<_> = video.frames().collect::<Result<_>>().unwrap();
		assert_eq!(frames.iter().map(|f| u32::from(f.delay_ms)).collect::<Vec<_>>(), [65535, 65535, 18930, 20]);
		assert_eq!(frames[1].kind, FrameKind::Delta);

		let back = Clip::from_video(&video).unwrap();
		assert_eq!(back.duration(), ms(150_020));
	}

	#[test]
	fn keeps_the_loop_count_and_default_delay() {
		let mut c = clip(&[100]);
		c.loop_count = 3;
		c.default_delay_ms = 42;
		let bytes = c.to_bytes(&WriteOptions::default()).unwrap();
		let h = *Video::parse(&bytes).unwrap().header();
		assert_eq!((h.loop_count, h.default_delay_ms), (3, 42));
	}

	#[test]
	fn an_empty_clip_cannot_be_written() {
		let mut c = clip(&[]);
		c.frames.clear();
		assert_eq!(c.to_bytes(&WriteOptions::default()).unwrap_err(), Error::NoFrames);
	}

	#[cfg(feature = "lz4")]
	#[test]
	fn lz4_output_reads_back_the_same() {
		let c = clip(&[100, 50, 200]);
		let bytes = c.to_bytes(&WriteOptions::default().compression(Compression::Lz4)).unwrap();
		let video = Video::parse(&bytes).unwrap();
		assert_eq!(video.compression(), Compression::Lz4);
		assert_eq!(Clip::from_video(&video).unwrap(), c);
	}

	#[cfg(not(feature = "lz4"))]
	#[test]
	fn lz4_output_needs_the_feature() {
		let c = clip(&[100]);
		let err = c.to_bytes(&WriteOptions::default().compression(Compression::Lz4)).unwrap_err();
		assert_eq!(err, Error::FeatureDisabled("lz4"));
	}

	#[cfg(feature = "zstd-write")]
	#[test]
	fn zstd_output_reads_back_the_same() {
		let c = clip(&[100, 50, 200]);
		let bytes = c.to_bytes(&WriteOptions::default().compression(Compression::Zstd).zstd_level(3)).unwrap();
		let video = Video::parse(&bytes).unwrap();
		assert_eq!(video.compression(), Compression::Zstd);
		assert_eq!(Clip::from_video(&video).unwrap(), c);
	}

	#[cfg(not(feature = "zstd-write"))]
	#[test]
	fn zstd_output_needs_the_feature() {
		let c = clip(&[100]);
		let err = c.to_bytes(&WriteOptions::default().compression(Compression::Zstd)).unwrap_err();
		assert_eq!(err, Error::FeatureDisabled("zstd-write"));
	}
}
