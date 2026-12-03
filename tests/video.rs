//! Needs the `ffmpeg` executable; tests are skipped (with a note) when it is missing.
#![cfg(feature = "encode")]

use clivid::encode::{EncodeOptions, encode, source};
use clivid::{Mode, Video};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn have_ffmpeg() -> bool {
	Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A 1-second, 10 fps, 160x90 colour test pattern.
fn make_video(name: &str) -> Option<PathBuf> {
	if !have_ffmpeg() {
		eprintln!("skipping: ffmpeg not found");
		return None;
	}
	let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
	let status = Command::new("ffmpeg")
		.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=1:size=160x90:rate=10"])
		.args(["-pix_fmt", "yuv420p"])
		.arg(&path)
		.status()
		.unwrap();
	assert!(status.success());
	Some(path)
}

fn opts(mode: Mode) -> EncodeOptions {
	EncodeOptions { mode, max_cols: 40, max_rows: 12, ..Default::default() }
}

#[test]
fn encodes_mp4_at_requested_fps() {
	let Some(path) = make_video("clivid-test.mp4") else { return };
	let o = opts(Mode::HalfBlock);
	let video_opts = source::VideoOptions { fps: 5.0, ..Default::default() };
	let frames = source::load_auto(&path, &o, &video_opts).unwrap();

	assert_eq!(frames.len(), 5);
	assert!(frames.iter().all(|(_, delay)| *delay == 200));
	// 160x90 into 40x12 cells: width-limited, 40 columns and 90/160*40/2 = 11.25 -> 11 rows.
	assert_eq!(frames[0].0.dimensions(), (40, 22));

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
	let video_opts = source::VideoOptions { fps: 10.0, start: Some(0.5), duration: Some(0.3) };
	let frames = source::load_auto(&path, &opts(Mode::Braille), &video_opts).unwrap();
	assert_eq!(frames.len(), 3);

	let past_end = source::VideoOptions { start: Some(30.0), ..Default::default() };
	assert!(source::load_auto(&path, &opts(Mode::Braille), &past_end).is_err());
}

#[test]
fn fractional_fps_delays_do_not_drift() {
	let Some(path) = make_video("clivid-fps.mp4") else { return };
	let video_opts = source::VideoOptions { fps: 3.0, ..Default::default() };
	let frames = source::load_auto(&path, &opts(Mode::HalfBlock), &video_opts).unwrap();
	let total: u32 = frames.iter().map(|(_, d)| *d as u32).sum();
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

	let bad_fps = source::VideoOptions { fps: 0.0, ..Default::default() };
	assert!(source::load_video(&junk, &bad_fps, Some((8, 8))).is_err());
}
