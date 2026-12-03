//! Reading still and animated images into RGBA frames with delays.

use image::{AnimationDecoder, ImageFormat, RgbaImage, codecs::gif::GifDecoder};
use std::io::{BufRead, Seek};
use std::path::Path;

/// A decoded frame and its display time in ms (0 = use the encoder's default).
pub type TimedFrame = (RgbaImage, u16);

/// Delay used when a GIF frame specifies none; matches what browsers do.
const GIF_FALLBACK_DELAY_MS: u16 = 100;

/// Load an image file. Animated GIFs yield every frame, other formats yield one.
pub fn load(path: &Path) -> image::ImageResult<Vec<TimedFrame>> {
	let file = std::io::BufReader::new(std::fs::File::open(path)?);
	load_from_reader(file)
}

pub fn load_from_reader(mut reader: impl BufRead + Seek) -> image::ImageResult<Vec<TimedFrame>> {
	let format = image::guess_format(peek(&mut reader)?.as_slice())?;
	if format == ImageFormat::Gif {
		return load_gif(reader);
	}
	let img = image::load(reader, format)?;
	Ok(vec![(img.to_rgba8(), 0)])
}

/// Read the first few bytes for format detection, then rewind.
fn peek(reader: &mut (impl BufRead + Seek)) -> std::io::Result<Vec<u8>> {
	let mut head = vec![0u8; 16];
	let mut filled = 0;
	while filled < head.len() {
		let n = std::io::Read::read(reader, &mut head[filled..])?;
		if n == 0 {
			break;
		}
		filled += n;
	}
	head.truncate(filled);
	reader.rewind()?;
	Ok(head)
}

fn load_gif(reader: impl BufRead + Seek) -> image::ImageResult<Vec<TimedFrame>> {
	let decoder = GifDecoder::new(reader)?;
	let mut frames = Vec::new();
	// The decoder composites each frame onto the full canvas, honouring disposal methods.
	for frame in decoder.into_frames() {
		let frame = frame?;
		let (numer, denom) = frame.delay().numer_denom_ms();
		let ms = (numer as u64 / denom.max(1) as u64).min(u16::MAX as u64) as u16;
		let delay = if ms == 0 { GIF_FALLBACK_DELAY_MS } else { ms };
		frames.push((frame.into_buffer(), delay));
	}
	Ok(frames)
}
