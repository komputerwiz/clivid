use clivid::{Mode, Playback, Video};
use clivid_macros::include_video;
use std::time::Duration;

static PLAIN: &[u8] = include_video!("tests/fixtures/pattern.png");

static PACKED: &[u8] = include_video!(
	"tests/fixtures/pattern.png",
	mode = "braille",
	cols = 20,
	rows = 5,
	lz4 = true,
	loops = 2, // trailing comma is fine
);

const ANIMATION: &[u8] = include_video!("tests/fixtures/anim.gif", mode = "ascii", cols = 8, rows = 4);

#[test]
fn defaults_match_the_cli() {
	let video = Video::parse(PLAIN).unwrap();
	let h = video.header();
	assert_eq!(h.mode, Mode::HalfBlock);
	assert_eq!(h.frame_count, 1);
	assert_eq!(h.loop_count, 0);
	assert!(!video.is_compressed());
	// 64x32 pixels fit easily in 80x24 cells, and are scaled up to fill them.
	assert!(h.cols <= 80 && h.rows <= 24);
}

#[test]
fn settings_are_applied() {
	let video = Video::parse(PACKED).unwrap();
	let h = video.header();
	assert_eq!(h.mode, Mode::Braille);
	assert!(h.cols <= 20 && h.rows <= 5);
	assert_eq!(h.loop_count, 2);
	assert!(video.is_compressed());
}

#[test]
fn animated_gifs_keep_their_frames_and_timing() {
	let video = Video::parse(ANIMATION).unwrap();
	assert_eq!(video.header().frame_count, 3);
	assert_eq!(video.header().mode, Mode::Ascii);

	let mut playback = Playback::new(&video).unwrap();
	playback.tick(&video, Duration::from_millis(100)).unwrap();
	assert_eq!(playback.frame_index(), 1);
}

#[test]
fn works_as_an_expression() {
	let video = Video::parse(include_video!("tests/fixtures/pattern.png", mode = "sextant", cols = 10, rows = 3)).unwrap();
	assert_eq!(video.header().mode, Mode::Sextant);
}
