use crate::{Error, Result};
use image::RgbaImage;

/// One source frame: 8-bit RGBA pixels and how long to show them.
///
/// This is the picture type of the encoder, so callers never need the `image` crate to use it.
/// A delay of 0 means the encoder's default delay.
///
/// ```
/// use clivid::encode::RgbaFrame;
///
/// // Two pixels side by side: opaque red, then opaque blue.
/// let pixels = vec![255, 0, 0, 255, 0, 0, 255, 255];
/// let frame = RgbaFrame::new(2, 1, pixels, 100)?;
/// assert_eq!((frame.width(), frame.height(), frame.delay_ms()), (2, 1, 100));
/// # Ok::<(), clivid::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaFrame {
	image: RgbaImage,
	delay_ms: u16,
}

impl RgbaFrame {
	/// A frame of `width` x `height` pixels, given row by row as `r, g, b, a` bytes. The buffer
	/// is used as it is, not copied.
	///
	/// Fails with [`Error::InvalidOption`] when `pixels` is not exactly `width * height * 4` bytes.
	pub fn new(width: u32, height: u32, pixels: Vec<u8>, delay_ms: u16) -> Result<Self> {
		let image = RgbaImage::from_raw(width, height, pixels)
			.ok_or(Error::InvalidOption("the pixel buffer must be exactly width * height * 4 bytes"))?;
		Ok(Self { image, delay_ms })
	}

	/// The same pixels shown for `delay_ms` instead.
	#[must_use]
	pub fn with_delay_ms(mut self, delay_ms: u16) -> Self {
		self.delay_ms = delay_ms;
		self
	}

	/// Width in pixels.
	pub fn width(&self) -> u32 {
		self.image.width()
	}

	/// Height in pixels.
	pub fn height(&self) -> u32 {
		self.image.height()
	}

	/// How long to show the frame in ms; 0 means the encoder's default delay.
	pub fn delay_ms(&self) -> u16 {
		self.delay_ms
	}

	/// The pixels, row by row, as `r, g, b, a` bytes.
	pub fn pixels(&self) -> &[u8] {
		self.image.as_raw()
	}

	/// Take the pixel buffer back.
	pub fn into_pixels(self) -> Vec<u8> {
		self.image.into_raw()
	}

	/// Wrap a decoded image, which has the layout `new` checks for.
	pub(crate) fn from_image(image: RgbaImage, delay_ms: u16) -> Self {
		Self { image, delay_ms }
	}

	pub(crate) fn image(&self) -> &RgbaImage {
		&self.image
	}
}
