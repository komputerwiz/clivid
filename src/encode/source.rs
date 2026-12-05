//! Reading still images, animated GIFs and video into RGBA frames with delays.
//!
//! Video is decoded by running the `ffmpeg` executable, which must be on `PATH`.

use super::{EncodeOptions, pixel_size};
use image::{AnimationDecoder, ImageFormat, RgbaImage, codecs::gif::GifDecoder};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// A decoded frame and its display time in ms (0 = use the encoder's default).
/// A decoded frame and its delay in milliseconds.
pub type TimedFrame = (RgbaImage, u16);

/// Delay used when a GIF frame specifies none; matches what browsers do.
const GIF_FALLBACK_DELAY_MS: u16 = 100;

/// Why an input could not be loaded.
#[derive(Debug)]
pub enum LoadError {
	/// The image or GIF could not be decoded.
	Image(image::ImageError),
	/// The file could not be read.
	Io(io::Error),
	/// `ffmpeg` is missing, failed, or produced unusable output.
	Ffmpeg(String),
}

impl fmt::Display for LoadError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			LoadError::Image(e) => write!(f, "{e}"),
			LoadError::Io(e) => write!(f, "{e}"),
			LoadError::Ffmpeg(msg) => write!(f, "ffmpeg: {msg}"),
		}
	}
}

impl std::error::Error for LoadError {}

impl From<image::ImageError> for LoadError {
	fn from(e: image::ImageError) -> Self {
		LoadError::Image(e)
	}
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
	/// Seconds to skip at the start.
	pub start: Option<f64>,
	/// Seconds to read after `start`.
	pub duration: Option<f64>,
}

impl VideoOptions {
	setters! {
		set fps: f64,
		some start: f64,
		some duration: f64,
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
pub fn load_auto(path: &Path, opts: &EncodeOptions, video: &VideoOptions) -> Result<Vec<TimedFrame>, LoadError> {
	let mut file = BufReader::new(std::fs::File::open(path)?);
	let head = peek(&mut file)?;
	match image::guess_format(&head) {
		Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif) => Ok(load_from_reader(file)?),
		_ => {
			let (w, h) = probe_size(path, video.start)?;
			load_video(path, video, Some(pixel_size(w, h, opts)))
		}
	}
}

/// Load an image file. Animated GIFs yield every frame, other formats yield one.
pub fn load(path: &Path) -> image::ImageResult<Vec<TimedFrame>> {
	let file = BufReader::new(std::fs::File::open(path)?);
	load_from_reader(file)
}

/// Decode PNG, JPEG or GIF data. A GIF gives every frame with its own delay; the others give
/// one frame with a delay of 0.
pub fn load_from_reader(mut reader: impl BufRead + Seek) -> image::ImageResult<Vec<TimedFrame>> {
	let format = image::guess_format(peek(&mut reader)?.as_slice())?;
	if format == ImageFormat::Gif {
		return load_gif(reader);
	}
	let img = image::load(reader, format)?;
	Ok(vec![(img.to_rgba8(), 0)])
}

/// Read the first few bytes for format detection, then rewind.
fn peek(reader: &mut (impl BufRead + Seek)) -> io::Result<Vec<u8>> {
	let mut head = vec![0u8; 16];
	let filled = read_full(reader, &mut head)?;
	head.truncate(filled);
	reader.rewind()?;
	Ok(head)
}

fn load_gif(reader: impl BufRead + Seek) -> image::ImageResult<Vec<TimedFrame>> {
	let decoder = GifDecoder::new(reader)?;
	let mut frames = Vec::new();
	// The decoder composites each frame onto the full canvas, honoring disposal methods.
	for frame in decoder.into_frames() {
		let frame = frame?;
		let (numer, denom) = frame.delay().numer_denom_ms();
		let ms = (numer as u64 / denom.max(1) as u64).min(u16::MAX as u64) as u16;
		let delay = if ms == 0 { GIF_FALLBACK_DELAY_MS } else { ms };
		frames.push((frame.into_buffer(), delay));
	}
	Ok(frames)
}

/// Size in pixels of a video's first frame, after rotation metadata is applied.
pub(crate) fn probe_size(path: &Path, start: Option<f64>) -> Result<(u32, u32), LoadError> {
	let mut cmd = ffmpeg();
	if let Some(start) = start {
		cmd.arg("-ss").arg(start.to_string());
	}
	cmd.arg("-i").arg(path).args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);

	let output = run_to_end(cmd)?;
	let img = image::load_from_memory(&output).map_err(|_| LoadError::Ffmpeg("could not decode a video frame".into()))?;
	Ok((img.width(), img.height()))
}

/// Decode a video with `ffmpeg`. With `size`, frames are scaled to exactly that many
/// pixels; otherwise they keep the source size.
pub fn load_video(path: &Path, opts: &VideoOptions, size: Option<(u32, u32)>) -> Result<Vec<TimedFrame>, LoadError> {
	if !(opts.fps.is_finite() && opts.fps > 0.0) {
		return Err(LoadError::Ffmpeg("fps must be positive".into()));
	}
	let (width, height) = match size {
		Some(size) => size,
		None => probe_size(path, opts.start)?,
	};

	let mut cmd = ffmpeg();
	if let Some(start) = opts.start {
		cmd.arg("-ss").arg(start.to_string());
	}
	cmd.arg("-i").arg(path);
	if let Some(duration) = opts.duration {
		cmd.arg("-t").arg(duration.to_string());
	}
	cmd.arg("-vf")
		.arg(format!("fps={},scale={width}:{height}:flags=lanczos", opts.fps))
		.args(["-an", "-sn", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);

	let mut child = spawn(cmd)?;
	let stderr = drain_stderr(&mut child);
	let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));

	let frame_len = width as usize * height as usize * 4;
	let mut frames: Vec<TimedFrame> = Vec::new();
	let mut buf = vec![0u8; frame_len];
	let read_result: Result<(), LoadError> = loop {
		match read_full(&mut stdout, &mut buf) {
			Ok(0) => break Ok(()),
			Ok(n) if n < frame_len => break Err(LoadError::Ffmpeg("output ended in the middle of a frame".into())),
			Ok(_) => {}
			Err(e) => break Err(e.into()),
		}
		// Round cumulative time so delays don't drift for fps values like 12 or 29.97.
		let n = frames.len() as f64;
		let delay = ((n + 1.0) * 1000.0 / opts.fps).round() - (n * 1000.0 / opts.fps).round();
		let img = RgbaImage::from_raw(width, height, buf.clone()).expect("buffer matches dimensions");
		frames.push((img, delay.clamp(1.0, u16::MAX as f64) as u16));
	};
	drop(stdout);

	let status = child.wait()?;
	let stderr = stderr.join().unwrap_or_default();
	read_result?;
	if !status.success() {
		return Err(LoadError::Ffmpeg(failure_message(&stderr, status)));
	}
	if frames.is_empty() {
		return Err(LoadError::Ffmpeg("no frames decoded (is --start past the end of the video?)".into()));
	}
	Ok(frames)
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
