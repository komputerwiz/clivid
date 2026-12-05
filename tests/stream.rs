//! `clivid encode` on a video: the output must equal encoding all the frames at once for a
//! short video, and a video with more frames than the palette sample must still encode fully.
//! Needs `ffmpeg`; skipped, with a note, when it is missing.
#![cfg(feature = "cli")]

use clivid::Video;
use clivid::encode::{EncodeOptions, encode, source};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn make_video(name: &str, seconds: u32) -> Option<PathBuf> {
	let have = Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
	if !have {
		eprintln!("skipping: ffmpeg not found");
		return None;
	}
	let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
	let status = Command::new("ffmpeg")
		.args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc2=duration={seconds}:size=160x90:rate=10")])
		.args(["-pix_fmt", "yuv420p"])
		.arg(&path)
		.status()
		.unwrap();
	assert!(status.success());
	Some(path)
}

fn run_cli(input: &Path, output: &Path, extra: &[&str]) {
	let status = Command::new(env!("CARGO_BIN_EXE_clivid"))
		.arg("encode")
		.arg(input)
		.arg("-o")
		.arg(output)
		.args(["--mode", "quadrant", "--cols", "40", "--rows", "12", "--fps", "10"])
		.args(extra)
		.stderr(Stdio::null())
		.status()
		.unwrap();
	assert!(status.success());
}

#[test]
fn a_short_video_encodes_exactly_as_before() {
	let Some(input) = make_video("stream-short.mp4", 5) else { return };
	let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-short.cvid");
	run_cli(&input, &output, &[]);

	let opts = EncodeOptions::default().mode(clivid::Mode::Quadrant).max_cols(40).max_rows(12);
	let video_opts = source::VideoOptions::default().fps(10.0);
	let frames = source::load_auto(&input, &opts, &video_opts).unwrap();
	assert_eq!(frames.len(), 50);
	assert_eq!(std::fs::read(&output).unwrap(), encode(&frames, &opts).unwrap());
}

#[test]
fn a_video_longer_than_the_palette_sample_encodes_every_frame() {
	// 30 s at 10 fps is 300 frames, more than the 256 kept for choosing the palette.
	let Some(input) = make_video("stream-long.mp4", 30) else { return };
	let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-long.cvid");
	run_cli(&input, &output, &["--lz4"]);

	let bytes = std::fs::read(&output).unwrap();
	let video = Video::parse(&bytes).unwrap();
	assert_eq!(video.header().frame_count, 300);
	let mut decoder = video.decoder();
	let mut total_ms = 0u32;
	for frame in video.frames() {
		let frame = frame.unwrap();
		total_ms += u32::from(frame.delay_ms);
		decoder.apply(&frame).unwrap();
	}
	assert_eq!(total_ms, 30_000);
}
