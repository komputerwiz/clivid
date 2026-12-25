//! Needs the `ffmpeg` executable; tests are skipped (with a note) when it is missing.
#![cfg(feature = "encode")]

mod common;

use clivid::encode::{EncodeOptions, Encoder, encode, source};
use clivid::{Mode, Video};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A 1-second video.
fn make_video(name: &str) -> Option<PathBuf> {
	common::make_test_video(name, 1)
}

fn opts(mode: Mode) -> EncodeOptions {
	EncodeOptions::default().mode(mode).max_cols(40).max_rows(12)
}

#[test]
fn encodes_mp4_at_requested_fps() {
	let Some(path) = make_video("clivid-test.mp4") else { return };
	let o = opts(Mode::HalfBlock);
	let video_opts = source::VideoOptions::default().fps(5.0);
	let frames = source::load_auto(&path, &o, &video_opts).unwrap();

	assert_eq!(frames.len(), 5);
	assert!(frames.iter().all(|f| f.delay_ms() == 200));
	// 160x90 into 40x12 cells: width-limited, 40 columns and 90/160*40/2 = 11.25 -> 11 rows.
	assert_eq!((frames[0].width(), frames[0].height()), (40, 22));

	let bytes = encode(&frames, &o).unwrap();
	let video = Video::parse(&bytes).unwrap();
	assert_eq!((video.header().cols, video.header().rows), (40, 11));
	assert_eq!(video.header().frame_count, 5);
	let mut dec = video.decoder();
	for frame in video.frames() {
		dec.apply(&frame.unwrap()).unwrap();
	}
}

#[test]
fn start_and_duration_trim_the_video() {
	let Some(path) = make_video("clivid-trim.mp4") else { return };
	let video_opts = source::VideoOptions::default().fps(10.0).start(Duration::from_millis(500)).duration(Duration::from_millis(300));
	let frames = source::load_auto(&path, &opts(Mode::Braille), &video_opts).unwrap();
	assert_eq!(frames.len(), 3);

	let past_end = source::VideoOptions::default().start(Duration::from_secs(30));
	assert!(source::load_auto(&path, &opts(Mode::Braille), &past_end).is_err());
}

#[test]
fn fractional_fps_delays_do_not_drift() {
	let Some(path) = make_video("clivid-fps.mp4") else { return };
	let video_opts = source::VideoOptions::default().fps(3.0);
	let frames = source::load_auto(&path, &opts(Mode::HalfBlock), &video_opts).unwrap();
	let total: u32 = frames.iter().map(|f| f.delay_ms() as u32).sum();
	// 3 frames of 333.33ms: delays are 333, 334, 333 and sum exactly.
	assert_eq!(frames.len(), 3);
	assert_eq!(total, 1000);
}

#[test]
fn bad_inputs_report_clear_errors() {
	let o = opts(Mode::HalfBlock);
	let missing = source::load_auto(Path::new("/definitely/not/here.mp4"), &o, &Default::default());
	assert!(missing.is_err());

	let Some(_) = make_video("clivid-err.mp4") else { return };
	let junk = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clivid-junk.bin");
	std::fs::write(&junk, b"this is not a video at all").unwrap();
	let err = source::load_auto(&junk, &o, &Default::default()).unwrap_err();
	assert!(err.to_string().starts_with("ffmpeg:"), "{err}");

	let bad_fps = source::VideoOptions::default().fps(0.0);
	assert!(source::load_video(&junk, &bad_fps, Some((8, 8))).is_err());
}

#[test]
fn a_streamed_video_encodes_like_a_loaded_one() {
	let Some(path) = make_video("clivid-stream.mp4") else { return };
	let o = opts(Mode::Octant);
	let video_opts = source::VideoOptions::default().fps(8.0);
	let loaded = source::load_auto(&path, &o, &video_opts).unwrap();

	let streamed: Vec<_> = source::stream_video(&path, &o, &video_opts).unwrap().collect::<Result<_, _>>().unwrap();
	assert_eq!(streamed, loaded);

	// Two passes through the stream, as the command line does, give the same file as encoding
	// all the frames at once.
	let (width, height) = (loaded[0].width(), loaded[0].height());
	let samples: Vec<_> = source::stream_video(&path, &o, &video_opts).unwrap().map(|f| f.unwrap()).collect();
	let mut encoder = Encoder::new(width, height, samples, &o).unwrap();
	for frame in source::stream_video(&path, &o, &video_opts).unwrap() {
		encoder.push(&frame.unwrap()).unwrap();
	}
	assert_eq!(encoder.finish(), encode(&loaded, &o).unwrap());
}

#[test]
fn dropping_a_stream_early_stops_ffmpeg() {
	let Some(path) = make_video("clivid-early.mp4") else { return };
	// At 1000 fps the second of video is a thousand frames; one is taken and the rest dropped.
	let video_opts = source::VideoOptions::default().fps(1000.0);
	let started = std::time::Instant::now();
	let mut frames = source::stream_video(&path, &opts(Mode::HalfBlock), &video_opts).unwrap();
	assert!(frames.next().unwrap().is_ok());
	drop(frames);
	assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn a_stream_reports_a_failure_as_its_last_item() {
	let Some(path) = make_video("clivid-stream-err.mp4") else { return };
	let past_end = source::VideoOptions::default().start(Duration::from_secs(30));
	let mut frames = source::stream_video(&path, &opts(Mode::HalfBlock), &past_end).map(|f| f.collect::<Vec<_>>()).unwrap_or_default();
	// Either probing the first frame failed (no stream) or the stream's only item is the error.
	assert!(frames.len() <= 1);
	assert!(frames.pop().is_none_or(|item| item.is_err()));
}
