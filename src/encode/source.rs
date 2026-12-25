//! Reading still images, animated GIFs and video into RGBA frames with delays.
//!
//! Video is decoded by running the `ffmpeg` executable, which must be on `PATH`.

use super::{EncodeOptions, RgbaFrame, pixel_size};
use image::{AnimationDecoder, ImageFormat, RgbaImage, codecs::gif::GifDecoder};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;

/// Delay used when a GIF frame specifies none; matches what browsers do.
const GIF_FALLBACK_DELAY_MS: u16 = 100;

/// Why an input could not be loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum LoadError {
	/// The image or GIF could not be decoded. The error comes from the decoder behind it, which
	/// is not part of this crate's API, so it is only available as a trait object.
	Decode(Box<dyn std::error::Error + Send + Sync>),
	/// The file could not be read.
	Io(io::Error),
	/// `ffmpeg` is missing, failed, or produced unusable output.
	Ffmpeg(String),
}

impl fmt::Display for LoadError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			LoadError::Decode(e) => write!(f, "{e}"),
			LoadError::Io(e) => write!(f, "{e}"),
			LoadError::Ffmpeg(msg) => write!(f, "ffmpeg: {msg}"),
		}
	}
}

impl std::error::Error for LoadError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			LoadError::Decode(e) => Some(e.as_ref()),
			LoadError::Io(e) => Some(e),
			_ => None,
		}
	}
}

fn decode_error(e: image::ImageError) -> LoadError {
	LoadError::Decode(Box::new(e))
}

impl From<io::Error> for LoadError {
	fn from(e: io::Error) -> Self {
		LoadError::Io(e)
	}
}

/// How to sample a video file with `ffmpeg`. Build one with [`Default`] and the setter methods.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VideoOptions {
	/// Frames per second to sample the video at.
	pub fps: f64,
	/// Time to skip at the start.
	pub start: Option<Duration>,
	/// Time to read after `start`.
	pub duration: Option<Duration>,
}

impl VideoOptions {
	setters! {
		set fps: f64,
		some start: Duration,
		some duration: Duration,
	}
}

impl Default for VideoOptions {
	fn default() -> Self {
		Self { fps: 10.0, start: None, duration: None }
	}
}

/// Load any supported input. PNG, JPEG and GIF are read directly (GIFs keep every frame
/// and their own timing); anything else is treated as video and decoded with `ffmpeg`,
/// scaled to the size `opts` will encode it at.
///
/// This holds every frame in memory. For a long video, use [`stream_video`] with
/// [`Encoder`](super::Encoder) instead.
pub fn load_auto(path: &Path, opts: &EncodeOptions, video: &VideoOptions) -> Result<Vec<RgbaFrame>, LoadError> {
	if is_image(path)? { load_from_reader(BufReader::new(std::fs::File::open(path)?)) } else { stream_video(path, opts, video)?.collect() }
}

/// Whether the file is a PNG, JPEG or GIF, which [`load`] reads directly. Anything else is
/// treated as video, for [`stream_video`] and [`load_video`].
pub fn is_image(path: &Path) -> io::Result<bool> {
	let mut file = BufReader::new(std::fs::File::open(path)?);
	let head = peek(&mut file)?;
	Ok(matches!(image::guess_format(&head), Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif)))
}

/// Decode a video with `ffmpeg`, scaled to the size `opts` will encode it at, and give the
/// frames one at a time as `ffmpeg` produces them.
///
/// Reading the whole iterator costs the same as [`load_auto`] but holds only one frame at
/// a time. An error from `ffmpeg` (or a video with no frames) comes as the last item.
pub fn stream_video(path: &Path, opts: &EncodeOptions, video: &VideoOptions) -> Result<VideoFrames, LoadError> {
	let (w, h) = probe_size(path, video.start)?;
	video_frames(path, video, Some(pixel_size(w, h, opts)))
}

/// Load an image file. Animated GIFs yield every frame, other formats yield one.
pub fn load(path: &Path) -> Result<Vec<RgbaFrame>, LoadError> {
	let file = BufReader::new(std::fs::File::open(path)?);
	load_from_reader(file)
}

/// Decode PNG, JPEG or GIF data. A GIF gives every frame with its own delay; the others give
/// one frame with a delay of 0.
pub fn load_from_reader(mut reader: impl BufRead + Seek) -> Result<Vec<RgbaFrame>, LoadError> {
	let format = image::guess_format(peek(&mut reader)?.as_slice()).map_err(decode_error)?;
	if format == ImageFormat::Gif {
		return load_gif(reader);
	}
	let img = image::load(reader, format).map_err(decode_error)?;
	Ok(vec![RgbaFrame::from_image(img.to_rgba8(), 0)])
}

/// Read the first few bytes for format detection, then rewind.
fn peek(reader: &mut (impl BufRead + Seek)) -> io::Result<Vec<u8>> {
	let mut head = vec![0u8; 16];
	let filled = read_full(reader, &mut head)?;
	head.truncate(filled);
	reader.rewind()?;
	Ok(head)
}

fn load_gif(reader: impl BufRead + Seek) -> Result<Vec<RgbaFrame>, LoadError> {
	let decoder = GifDecoder::new(reader).map_err(decode_error)?;
	let mut frames = Vec::new();
	// The decoder composites each frame onto the full canvas, honoring disposal methods.
	for frame in decoder.into_frames() {
		let frame = frame.map_err(decode_error)?;
		let (numer, denom) = frame.delay().numer_denom_ms();
		let ms = (numer as u64 / denom.max(1) as u64).min(u16::MAX as u64) as u16;
		let delay = if ms == 0 { GIF_FALLBACK_DELAY_MS } else { ms };
		frames.push(RgbaFrame::from_image(frame.into_buffer(), delay));
	}
	Ok(frames)
}

/// Size in pixels of a video's first frame, after rotation metadata is applied.
pub(crate) fn probe_size(path: &Path, start: Option<Duration>) -> Result<(u32, u32), LoadError> {
	let mut cmd = ffmpeg();
	if let Some(start) = start {
		cmd.arg("-ss").arg(start.as_secs_f64().to_string());
	}
	cmd.arg("-i").arg(path).args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);

	let output = run_to_end(cmd)?;
	let img = image::load_from_memory(&output).map_err(|_| LoadError::Ffmpeg("could not decode a video frame".into()))?;
	Ok((img.width(), img.height()))
}

/// Decode a video with `ffmpeg`. With `size`, frames are scaled to exactly that many
/// pixels; otherwise they keep the source size.
pub fn load_video(path: &Path, opts: &VideoOptions, size: Option<(u32, u32)>) -> Result<Vec<RgbaFrame>, LoadError> {
	video_frames(path, opts, size)?.collect()
}

/// The frames of a video being decoded by `ffmpeg`; see [`stream_video`].
///
/// Dropping it early stops `ffmpeg`.
pub struct VideoFrames {
	child: Child,
	stdout: BufReader<ChildStdout>,
	stderr: Option<JoinHandle<String>>,
	buf: Vec<u8>,
	width: u32,
	height: u32,
	fps: f64,
	count: u64,
	done: bool,
}

fn video_frames(path: &Path, opts: &VideoOptions, size: Option<(u32, u32)>) -> Result<VideoFrames, LoadError> {
	if !(opts.fps.is_finite() && opts.fps > 0.0) {
		return Err(LoadError::Ffmpeg("fps must be positive".into()));
	}
	let (width, height) = match size {
		Some(size) => size,
		None => probe_size(path, opts.start)?,
	};

	let mut cmd = ffmpeg();
	if let Some(start) = opts.start {
		cmd.arg("-ss").arg(start.as_secs_f64().to_string());
	}
	cmd.arg("-i").arg(path);
	if let Some(duration) = opts.duration {
		cmd.arg("-t").arg(duration.as_secs_f64().to_string());
	}
	cmd.arg("-vf")
		.arg(format!("fps={},scale={width}:{height}:flags=lanczos", opts.fps))
		.args(["-an", "-sn", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);

	let mut child = spawn(cmd)?;
	let stderr = Some(drain_stderr(&mut child));
	let stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
	let buf = vec![0u8; width as usize * height as usize * 4];
	Ok(VideoFrames { child, stdout, stderr, buf, width, height, fps: opts.fps, count: 0, done: false })
}

impl VideoFrames {
	/// After the last frame: wait for `ffmpeg` and report how it ended, if badly.
	fn finish(&mut self) -> Option<Result<RgbaFrame, LoadError>> {
		self.done = true;
		let status = match self.child.wait() {
			Ok(status) => status,
			Err(e) => return Some(Err(e.into())),
		};
		let stderr = self.stderr.take().and_then(|t| t.join().ok()).unwrap_or_default();
		if !status.success() {
			return Some(Err(LoadError::Ffmpeg(failure_message(&stderr, status))));
		}
		if self.count == 0 {
			return Some(Err(LoadError::Ffmpeg("no frames decoded (is --start past the end of the video?)".into())));
		}
		None
	}

	/// After a failure to read: stop `ffmpeg` and report the failure.
	fn fail(&mut self, error: LoadError) -> Option<Result<RgbaFrame, LoadError>> {
		self.done = true;
		let _ = self.child.kill();
		let _ = self.child.wait();
		Some(Err(error))
	}
}

impl Iterator for VideoFrames {
	type Item = Result<RgbaFrame, LoadError>;

	fn next(&mut self) -> Option<Self::Item> {
		if self.done {
			return None;
		}
		match read_full(&mut self.stdout, &mut self.buf) {
			Ok(0) => return self.finish(),
			Ok(n) if n < self.buf.len() => return self.fail(LoadError::Ffmpeg("output ended in the middle of a frame".into())),
			Ok(_) => {}
			Err(e) => return self.fail(e.into()),
		}
		// Round cumulative time so delays don't drift for fps values like 12 or 29.97.
		let n = self.count as f64;
		let delay = ((n + 1.0) * 1000.0 / self.fps).round() - (n * 1000.0 / self.fps).round();
		let img = RgbaImage::from_raw(self.width, self.height, self.buf.clone()).expect("buffer matches dimensions");
		self.count += 1;
		Some(Ok(RgbaFrame::from_image(img, delay.clamp(1.0, u16::MAX as f64) as u16)))
	}
}

impl Drop for VideoFrames {
	fn drop(&mut self) {
		if !self.done {
			let _ = self.child.kill();
			let _ = self.child.wait();
		}
	}
}

fn ffmpeg() -> Command {
	let mut cmd = Command::new("ffmpeg");
	cmd.args(["-v", "error", "-nostdin"]);
	cmd
}

fn spawn(mut cmd: Command) -> Result<Child, LoadError> {
	cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
	cmd.spawn().map_err(|e| match e.kind() {
		io::ErrorKind::NotFound => LoadError::Ffmpeg("not found; install ffmpeg and make sure it is on PATH to read video files".into()),
		_ => LoadError::Io(e),
	})
}

/// Read stderr on its own thread so a chatty ffmpeg can never block on a full pipe.
fn drain_stderr(child: &mut Child) -> std::thread::JoinHandle<String> {
	let mut stderr = child.stderr.take().expect("stderr is piped");
	std::thread::spawn(move || {
		let mut text = String::new();
		let _ = stderr.read_to_string(&mut text);
		text
	})
}

fn run_to_end(cmd: Command) -> Result<Vec<u8>, LoadError> {
	let mut child = spawn(cmd)?;
	let stderr = drain_stderr(&mut child);
	let mut out = Vec::new();
	child.stdout.take().expect("stdout is piped").read_to_end(&mut out)?;
	let status = child.wait()?;
	let stderr = stderr.join().unwrap_or_default();
	if !status.success() {
		return Err(LoadError::Ffmpeg(failure_message(&stderr, status)));
	}
	Ok(out)
}

fn failure_message(stderr: &str, status: std::process::ExitStatus) -> String {
	let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
	match last {
		Some(line) => line.trim().to_string(),
		None => format!("exited with {status}"),
	}
}

/// Like `read_exact`, but returns how many bytes were read if the stream ends early.
fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
	let mut filled = 0;
	while filled < buf.len() {
		match reader.read(&mut buf[filled..]) {
			Ok(0) => break,
			Ok(n) => filled += n,
			Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
			Err(e) => return Err(e),
		}
	}
	Ok(filled)
}
