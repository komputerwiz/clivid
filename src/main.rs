use clap::{Args, Parser, Subcommand, ValueEnum};
use clivid::{
	Clip, ColorDepth, Compression, FrameKind, Mode, PlaybackOptions, Video,
	edit::WriteOptions,
	encode::{
		Dither, EncodeOptions, Encoder,
		source::{self, VideoOptions},
	},
	format::DEFAULT_ZSTD_LEVEL,
	player::term::PlayOptions,
};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressFinish, ProgressStyle};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::Duration;

#[derive(Parser)]
#[command(version, about = "Encode and play back video in the terminal")]
struct Cli {
	#[command(subcommand)]
	command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
	/// 1x2 per cell, every pixel exact; works everywhere (default)
	Half,
	/// 2x2 per cell, two colors
	Quadrant,
	/// 2x3 per cell, two colors; needs a font with Unicode 13 sextants
	Sextant,
	/// 2x4 per cell, two colors; needs a font with Unicode 16 octants
	Octant,
	/// 2x4 dots per cell, one color, dithered
	Braille,
	/// One character per pixel, chosen by brightness
	Ascii,
}

#[derive(Clone, Copy, ValueEnum)]
enum CompressionArg {
	/// Store the frames as they are
	None,
	/// Fast, smaller on flat content; needs clivid's `lz4` feature to read
	Lz4,
	/// Smallest; needs clivid's `zstd` feature to read
	Zstd,
}

impl From<CompressionArg> for Compression {
	fn from(c: CompressionArg) -> Compression {
		match c {
			CompressionArg::None => Compression::None,
			CompressionArg::Lz4 => Compression::Lz4,
			CompressionArg::Zstd => Compression::Zstd,
		}
	}
}

impl From<ModeArg> for Mode {
	fn from(m: ModeArg) -> Mode {
		match m {
			ModeArg::Half => Mode::HalfBlock,
			ModeArg::Quadrant => Mode::Quadrant,
			ModeArg::Sextant => Mode::Sextant,
			ModeArg::Octant => Mode::Octant,
			ModeArg::Braille => Mode::Braille,
			ModeArg::Ascii => Mode::Ascii,
		}
	}
}

/// A block of cells to keep, written `COLSxROWS+X+Y`.
#[derive(Clone, Copy, Debug)]
struct CropArg {
	cols: u16,
	rows: u16,
	x: u16,
	y: u16,
}

impl FromStr for CropArg {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, String> {
		let bad = || format!("expected COLSxROWS+X+Y (for example 40x12+5+2), got `{s}`");
		let (size, offset) = s.split_once('+').ok_or_else(bad)?;
		let (cols, rows) = size.split_once('x').ok_or_else(bad)?;
		let (x, y) = offset.split_once('+').ok_or_else(bad)?;
		let num = |v: &str| v.parse::<u16>().map_err(|_| bad());
		Ok(CropArg { cols: num(cols)?, rows: num(rows)?, x: num(x)?, y: num(y)? })
	}
}

/// Seconds to a whole number of milliseconds, rejecting values that make no sense.
fn seconds_to_duration(name: &str, seconds: f64) -> Result<Duration, String> {
	if !seconds.is_finite() || seconds < 0.0 {
		return Err(format!("--{name} must be zero or more seconds"));
	}
	Ok(Duration::from_millis((seconds * 1000.0).round() as u64))
}

// The arguments of `clivid encode`.
#[derive(Args)]
struct EncodeArgs {
	input: PathBuf,
	#[arg(short, long)]
	output: PathBuf,
	/// Maximum width in terminal columns
	#[arg(long, default_value_t = 80)]
	cols: u16,
	/// Maximum height in terminal rows
	#[arg(long, default_value_t = 24)]
	rows: u16,
	/// Palette size (2-256)
	#[arg(long, default_value_t = 256)]
	colors: u16,
	/// Frames between forced key frames
	#[arg(long, default_value_t = 60)]
	keyframe_interval: u32,
	/// Times the video should play by default (0 = forever)
	#[arg(long, default_value_t = 0)]
	loops: u16,
	/// How to compress the frames (an embedding app needs clivid's matching `lz4` or `zstd` feature)
	#[arg(long, value_enum, default_value = "none")]
	compress: CompressionArg,
	/// The zstd level, 1 to 22
	#[arg(long, default_value_t = DEFAULT_ZSTD_LEVEL)]
	zstd_level: i32,
	/// Same as `--compress lz4`
	#[arg(long, hide = true, conflicts_with = "compress")]
	lz4: bool,
	/// How to draw each cell
	#[arg(long, value_enum, default_value = "half")]
	mode: ModeArg,
	/// Braille only: none, floyd-steinberg, stucki, atkinson, jjn, burkes, sierra, sierra-2, sierra-lite, fan
	#[arg(long, default_value = "floyd-steinberg")]
	dither: Dither,
	/// Braille only: brightness (0-255) above which a dot is lit
	#[arg(long, default_value_t = 127)]
	threshold: u8,
	/// Braille: light dark pixels instead of bright ones. Ascii: reverse the ramp
	#[arg(long)]
	invert: bool,
	/// Video only: frames per second to sample
	#[arg(long, default_value_t = 10.0)]
	fps: f64,
	/// Video only: seconds to skip at the start
	#[arg(long)]
	start: Option<f64>,
	/// Video only: seconds to encode
	#[arg(long)]
	duration: Option<f64>,
}

// The arguments of `clivid play`.
#[derive(Args)]
struct PlayArgs {
	input: PathBuf,
	/// Number of times to play (0 = forever); defaults to the file's setting
	#[arg(long)]
	loops: Option<u16>,
	/// Color depth: truecolor, 256, 16 or mono (default: detect from the environment)
	#[arg(long)]
	colors: Option<ColorDepth>,
	/// Seconds into the video at which to start
	#[arg(long)]
	start: Option<f64>,
	/// Seconds to play, counted from --start
	#[arg(long, conflicts_with = "end")]
	duration: Option<f64>,
	/// Second at which to stop
	#[arg(long)]
	end: Option<f64>,
	/// Play this many times as fast (0.5 is half speed)
	#[arg(long, default_value_t = 1.0)]
	speed: f64,
	/// Redraw at most this many times per second, for slow terminals; timing is unaffected
	#[arg(long)]
	max_fps: Option<f64>,
	/// Draw in place below the prompt instead of full-screen, and leave the last frame there
	#[arg(long)]
	inline: bool,
}

// The arguments of `clivid edit`.
#[derive(Args)]
struct EditArgs {
	input: PathBuf,
	#[arg(short, long)]
	output: PathBuf,
	/// Seconds to cut from the start
	#[arg(long, conflicts_with_all = ["start_frame", "frame_count"])]
	start: Option<f64>,
	/// Second at which to stop
	#[arg(long, conflicts_with_all = ["duration", "start_frame", "frame_count"])]
	end: Option<f64>,
	/// Seconds to keep, counted from --start
	#[arg(long, conflicts_with_all = ["start_frame", "frame_count"])]
	duration: Option<f64>,
	/// Index of the first frame to keep (0 is the first)
	#[arg(long)]
	start_frame: Option<usize>,
	/// Number of frames to keep
	#[arg(long)]
	frame_count: Option<usize>,
	/// Play this many times as fast (0.5 is half speed)
	#[arg(long)]
	speed: Option<f64>,
	/// Drop frames to show at most this many per second; the duration stays the same
	#[arg(long)]
	fps: Option<f64>,
	/// Keep a block of cells, as COLSxROWS+X+Y (for example 40x12+5+2)
	#[arg(long)]
	crop: Option<CropArg>,
	/// Resize to fit this many columns, keeping the aspect ratio
	#[arg(long)]
	cols: Option<u16>,
	/// Resize to fit this many rows, keeping the aspect ratio
	#[arg(long)]
	rows: Option<u16>,
	/// Resizing braille: error diffusion, as for encode (use what the file was encoded with)
	#[arg(long, default_value = "floyd-steinberg")]
	dither: Dither,
	/// Resizing braille: brightness (0-255) above which a dot is lit
	#[arg(long, default_value_t = 127)]
	threshold: u8,
	/// Resizing braille or ascii: use the same setting the file was encoded with
	#[arg(long)]
	invert: bool,
	/// Times the video should play by default (0 = forever)
	#[arg(long)]
	loops: Option<u16>,
	/// How to compress the frames (default: as the input)
	#[arg(long, value_enum)]
	compress: Option<CompressionArg>,
	/// The zstd level, 1 to 22
	#[arg(long, default_value_t = DEFAULT_ZSTD_LEVEL)]
	zstd_level: i32,
	/// Same as `--compress lz4`
	#[arg(long, hide = true, conflicts_with_all = ["compress", "no_lz4"])]
	lz4: bool,
	/// Same as `--compress none`
	#[arg(long, hide = true, conflicts_with = "compress")]
	no_lz4: bool,
	/// Frames between forced key frames
	#[arg(long, default_value_t = 60)]
	keyframe_interval: u32,
}

#[derive(Subcommand)]
enum Command {
	/// Convert an image, animated GIF or video (needs ffmpeg) into a .cvid file
	Encode(EncodeArgs),
	/// Play a .cvid file full-screen
	///
	/// Keys: q, Esc or Ctrl-C quit; space pauses; Left and Right seek 5 seconds; + and - change
	/// the speed; 0 resets the speed; r restarts. --start and --duration (or --end) choose a
	/// range, and loops repeat just that range. Times are on the video's own timeline, before
	/// --speed is applied. None of these options change the file.
	Play(PlayArgs),
	/// Change an existing .cvid file: trim, retime, crop, resize, set loops
	///
	/// Edits are applied in this order whatever order they are given: trim (--start, --end,
	/// --duration, --start-frame, --frame-count; all on the original timeline), --speed,
	/// --fps, --crop, resize (--cols, --rows), --loops. The frames are rewritten, so the
	/// output may differ in size from the input even when only the loop count changes.
	Edit(EditArgs),
	/// Print information about a .cvid file
	Info { input: PathBuf },
}

fn main() -> ExitCode {
	match run(Cli::parse()) {
		Ok(()) => ExitCode::SUCCESS,
		Err(e) => {
			eprintln!("error: {e}");
			ExitCode::FAILURE
		}
	}
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
	match cli.command {
		Command::Encode(args) => run_encode(args),
		Command::Play(args) => run_play(args),
		Command::Edit(args) => run_edit(args),
		Command::Info { input } => run_info(&input),
	}
}

fn run_encode(args: EncodeArgs) -> Result<(), Box<dyn std::error::Error>> {
	let EncodeArgs {
		input,
		output,
		cols,
		rows,
		colors,
		keyframe_interval,
		loops,
		compress,
		zstd_level,
		lz4,
		mode,
		dither,
		threshold,
		invert,
		fps,
		start,
		duration,
	} = args;
	let opts = EncodeOptions::default()
		.mode(mode.into())
		.max_cols(cols)
		.max_rows(rows)
		.colors(colors)
		.keyframe_interval(keyframe_interval)
		.loops(loops)
		.compression(if lz4 { Compression::Lz4 } else { compress.into() })
		.zstd_level(zstd_level)
		.dither(dither)
		.threshold(threshold)
		.invert(invert);
	// The CLI already holds optional values, so it sets these fields directly.
	let mut video_opts = VideoOptions::default().fps(fps);
	video_opts.start = start.map(|s| seconds_to_duration("start", s)).transpose()?;
	video_opts.duration = duration.map(|d| seconds_to_duration("duration", d)).transpose()?;
	let (bytes, frames) = if source::is_image(&input)? {
		let spin = spinner("{spinner} decoding [{elapsed}]");
		let frames = source::load_auto(&input, &opts, &video_opts)?;
		spin.set_style(style("{spinner} encoding [{elapsed}]"));
		(clivid::encode::encode(&frames, &opts)?, frames.len())
	} else {
		encode_video(&input, &opts, &video_opts)?
	};
	eprintln!("read {frames} frame{}", if frames == 1 { "" } else { "s" });
	std::fs::write(&output, &bytes)?;
	eprintln!("wrote {} ({} bytes)", output.display(), bytes.len());
	Ok(())
}

/// Frames kept to choose the palette of a video. Clips this short use every frame.
const PALETTE_FRAMES: usize = 256;

/// Keeps an even spread of at most `limit` of the frames pushed into it, however many there
/// are: when it fills up it drops every other frame it holds and keeps only every second
/// frame from then on. Nothing is dropped from a stream of up to `limit` frames.
struct Thinned<T> {
	limit: usize,
	/// Of the frames seen, one in `stride` is kept.
	stride: usize,
	seen: usize,
	kept: Vec<T>,
}

impl<T> Thinned<T> {
	fn new(limit: usize) -> Self {
		Thinned { limit: limit.max(2), stride: 1, seen: 0, kept: Vec::new() }
	}

	fn push(&mut self, item: T) {
		if self.seen.is_multiple_of(self.stride) {
			self.kept.push(item);
			if self.kept.len() > self.limit {
				let mut position = 0;
				self.kept.retain(|_| {
					position += 1;
					position % 2 == 1
				});
				self.stride *= 2;
			}
		}
		self.seen += 1;
	}
}

/// Encode a video without holding its frames. A first pass through `ffmpeg` collects a spread
/// of frames to choose the palette from; a second pass encodes each frame as it arrives. That
/// decodes the video twice, but memory stays at the size of the output plus about
/// `PALETTE_FRAMES` frames. The output is the same as encoding all the frames at once for a
/// video of up to `PALETTE_FRAMES` frames; for a longer one the palette comes from the spread.
fn encode_video(
	input: &std::path::Path,
	opts: &EncodeOptions,
	video_opts: &VideoOptions,
) -> Result<(Vec<u8>, usize), Box<dyn std::error::Error>> {
	// The first pass only counts frames, unless --duration says roughly how many to expect.
	let expected = video_opts.duration.map(|d| (d.as_secs_f64() * video_opts.fps).ceil() as u64);
	let reading = match expected {
		Some(total) => ProgressBar::with_draw_target(Some(total), ProgressDrawTarget::stderr())
			.with_style(style("reading [{bar:30}] {pos}/{len} frames ({msg} of video) [{elapsed}]")),
		None => spinner("{spinner} reading {pos} frames ({msg} of video) [{elapsed}]"),
	}
	.with_finish(ProgressFinish::AndClear)
	.with_message("0:00");
	let mut sample = Thinned::new(PALETTE_FRAMES);
	for frame in source::stream_video(input, opts, video_opts)? {
		sample.push(frame?);
		reading.inc(1);
		reading.set_message(clock(reading.position() as f64 / video_opts.fps));
	}
	let total = reading.position();
	drop(reading);

	let samples = sample.kept;
	let (width, height) = (samples[0].width(), samples[0].height());
	let choosing = spinner("{spinner} choosing a palette [{elapsed}]");
	let mut encoder = Encoder::new(width, height, samples, opts)?;
	drop(choosing);

	let encoding = ProgressBar::with_draw_target(Some(total), ProgressDrawTarget::stderr())
		.with_style(style("encoding [{bar:30}] {pos}/{len} frames {percent}% [{elapsed}, about {eta} left]"))
		.with_finish(ProgressFinish::AndClear);
	let mut frames = 0;
	for frame in source::stream_video(input, opts, video_opts)? {
		encoder.push(&frame?)?;
		frames += 1;
		encoding.inc(1);
	}
	Ok((encoder.finish(), frames))
}

/// A progress bar template, which is a constant of ours and so cannot be invalid.
fn style(template: &str) -> ProgressStyle {
	ProgressStyle::with_template(template).expect("progress template is valid")
}

/// A spinner on stderr that clears itself when dropped. indicatif draws nothing at all unless
/// stderr is a terminal, so a pipe or a log file sees no progress output.
fn spinner(template: &str) -> ProgressBar {
	let spin =
		ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr()).with_style(style(template)).with_finish(ProgressFinish::AndClear);
	spin.enable_steady_tick(Duration::from_millis(100));
	spin
}

/// Seconds as `m:ss`.
fn clock(seconds: f64) -> String {
	let s = seconds as u64;
	format!("{}:{:02}", s / 60, s % 60)
}

fn run_play(args: PlayArgs) -> Result<(), Box<dyn std::error::Error>> {
	let PlayArgs { input, loops, colors, start, duration, end, speed, max_fps, inline } = args;
	let bytes = std::fs::read(&input)?;
	let video = Video::parse(&bytes)?;
	let from = seconds_to_duration("start", start.unwrap_or(0.0))?;
	let length = match (end, duration) {
		(Some(end), _) => {
			let end = seconds_to_duration("end", end)?;
			Some(end.checked_sub(from).filter(|n| !n.is_zero()).ok_or("--end must be after --start")?)
		}
		(None, Some(duration)) => Some(seconds_to_duration("duration", duration)?),
		(None, None) => None,
	};
	let mut playback = PlaybackOptions::default().start(from).speed(speed);
	playback.loops = loops;
	playback.duration = length;
	playback.max_fps = max_fps;
	let mut play_opts = PlayOptions::default().playback(playback).inline(inline);
	play_opts.depth = colors;
	clivid::player::term::play(&video, &play_opts)?;
	Ok(())
}

fn run_edit(args: EditArgs) -> Result<(), Box<dyn std::error::Error>> {
	let EditArgs {
		input,
		output,
		start,
		end,
		duration,
		start_frame,
		frame_count,
		speed,
		fps,
		crop,
		cols,
		rows,
		dither,
		threshold,
		invert,
		loops,
		compress,
		zstd_level,
		lz4,
		no_lz4,
		keyframe_interval,
	} = args;
	let bytes = std::fs::read(&input)?;
	let video = Video::parse(&bytes)?;
	let mut clip = Clip::from_video(&video)?;
	eprintln!("read {} frame{}, {:.2}s", clip.frames.len(), if clip.frames.len() == 1 { "" } else { "s" }, clip.duration().as_secs_f64());

	if start.is_some() || end.is_some() || duration.is_some() {
		let from = seconds_to_duration("start", start.unwrap_or(0.0))?;
		let to = match (end, duration) {
			(Some(end), _) => Some(seconds_to_duration("end", end)?),
			(None, Some(duration)) => Some(from + seconds_to_duration("duration", duration)?),
			(None, None) => None,
		};
		clip.trim_time(from, to)?;
	}
	if start_frame.is_some() || frame_count.is_some() {
		clip.trim_frames(start_frame.unwrap_or(0), frame_count)?;
	}
	if let Some(factor) = speed {
		clip.speed(factor)?;
	}
	if let Some(fps) = fps {
		clip.limit_fps(fps)?;
	}
	if let Some(CropArg { cols, rows, x, y }) = crop {
		clip.crop(x, y, cols, rows)?;
	}
	if cols.is_some() || rows.is_some() {
		let opts = EncodeOptions::default().dither(dither).threshold(threshold).invert(invert);
		clivid::encode::resize(&mut clip, cols.unwrap_or(u16::MAX), rows.unwrap_or(u16::MAX), &opts)?;
	}
	if let Some(loops) = loops {
		clip.loop_count = loops;
	}

	let compression = match (compress, lz4, no_lz4) {
		(Some(c), _, _) => c.into(),
		(None, true, _) => Compression::Lz4,
		(None, _, true) => Compression::None,
		(None, false, false) => video.compression(),
	};
	let write_opts = WriteOptions::default().keyframe_interval(keyframe_interval).compression(compression).zstd_level(zstd_level);
	let out = clip.to_bytes(&write_opts)?;
	std::fs::write(&output, &out)?;
	eprintln!(
		"wrote {} ({} bytes): {} frame{}, {:.2}s, {}x{} cells",
		output.display(),
		out.len(),
		clip.frames.len(),
		if clip.frames.len() == 1 { "" } else { "s" },
		clip.duration().as_secs_f64(),
		clip.cols,
		clip.rows
	);
	Ok(())
}

fn run_info(input: &Path) -> Result<(), Box<dyn std::error::Error>> {
	let bytes = std::fs::read(input)?;
	let video = Video::parse(&bytes)?;
	let h = video.header();
	let (mut keys, mut deltas, mut duration_ms) = (0u32, 0u32, 0u64);
	for frame in video.frames() {
		let frame = frame?;
		match frame.kind {
			FrameKind::Key => keys += 1,
			FrameKind::Delta => deltas += 1,
			_ => {}
		}
		duration_ms += frame.delay_ms as u64;
	}
	println!("mode:      {}", h.mode.name());
	println!("size:      {}x{} cells", h.cols, h.rows);
	println!("palette:   {} colors", video.palette_len());
	println!("frames:    {} ({keys} key, {deltas} delta)", h.frame_count);
	println!("duration:  {:.2}s", duration_ms as f64 / 1000.0);
	println!("loops:     {}", if h.loop_count == 0 { "forever".to_string() } else { h.loop_count.to_string() });
	if video.is_compressed() {
		println!(
			"{:<10} {} -> {} bytes of frame data",
			format!("{}:", video.compression().name()),
			video.frame_data_len(),
			video.stored_frame_data_len()
		);
	}
	println!("file size: {} bytes", bytes.len());
	println!("terminal:  {} color detected", ColorDepth::detect().name());
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn kept(limit: usize, count: usize) -> Vec<usize> {
		let mut thinned = Thinned::new(limit);
		for i in 0..count {
			thinned.push(i);
		}
		thinned.kept
	}

	#[test]
	fn a_short_stream_is_kept_whole() {
		assert_eq!(kept(8, 8), (0..8).collect::<Vec<_>>());
		assert_eq!(kept(8, 3), vec![0, 1, 2]);
		assert!(kept(8, 0).is_empty());
	}

	#[test]
	fn a_long_stream_is_thinned_evenly_and_stays_bounded() {
		for count in [9, 10, 17, 100, 1000, 12_345] {
			let frames = kept(8, count);
			assert!(frames.len() <= 8, "{count}: kept {}", frames.len());
			assert!(frames.len() >= 4, "{count}: kept only {}", frames.len());
			// The first frame stays, and the gaps are all the same.
			assert_eq!(frames[0], 0);
			let gap = frames[1] - frames[0];
			assert!(frames.windows(2).all(|w| w[1] - w[0] == gap), "{count}: {frames:?}");
			// The last frame kept is within one gap of the end, so the whole video is covered.
			assert!(count - 1 - frames.last().unwrap() < gap, "{count}: {frames:?}");
		}
	}
}
