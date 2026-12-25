//! `clivid encode` on a video: the output must equal encoding all the frames at once for a
//! short video, and a video with more frames than the palette sample must still encode fully.
//! Needs `ffmpeg`; skipped, with a note, when it is missing.
#![cfg(feature = "cli")]

mod common;

use clivid::encode::{EncodeOptions, encode, source};
use clivid::{Compression, Video};
use common::make_test_video as make_video;
use std::path::Path;
use std::process::{Command, Stdio};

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
	run_cli(&input, &output, &["--compress", "lz4"]);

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

/// Every frame's cells, as a decoder shows them after the frame.
fn all_cells(video: &Video) -> Vec<Vec<clivid::Cell>> {
	let mut decoder = video.decoder();
	video
		.frames()
		.map(|frame| {
			decoder.apply(&frame.unwrap()).unwrap();
			decoder.cells().to_vec()
		})
		.collect()
}

#[test]
fn zstd_output_shows_the_same_cells_as_plain_output() {
	let Some(input) = make_video("stream-zstd.mp4", 5) else { return };
	let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
	let (plain, packed) = (tmp.join("stream-zstd-plain.cvid"), tmp.join("stream-zstd.cvid"));
	run_cli(&input, &plain, &[]);
	run_cli(&input, &packed, &["--compress", "zstd", "--zstd-level", "5"]);

	let (plain, packed) = (std::fs::read(plain).unwrap(), std::fs::read(packed).unwrap());
	let (a, b) = (Video::parse(&plain).unwrap(), Video::parse(&packed).unwrap());
	assert_eq!((a.compression(), b.compression()), (Compression::None, Compression::Zstd));
	assert!(packed.len() < plain.len());
	assert_eq!(all_cells(&a), all_cells(&b));
}

#[test]
fn piped_stderr_carries_no_progress_output() {
	let Some(input) = make_video("stream-quiet.mp4", 5) else { return };
	let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-quiet.cvid");
	let result = Command::new(env!("CARGO_BIN_EXE_clivid"))
		.arg("encode")
		.arg(&input)
		.arg("-o")
		.arg(&output)
		.args(["--cols", "40", "--rows", "12"])
		.output()
		.unwrap();
	assert!(result.status.success());
	// Only the two summary lines: no carriage returns or escape sequences from a progress bar.
	let stderr = String::from_utf8(result.stderr).unwrap();
	assert!(!stderr.contains('\r') && !stderr.contains('\x1b'), "{stderr:?}");
	assert_eq!(stderr.lines().count(), 2, "{stderr:?}");
}

#[test]
fn a_terminal_shows_progress_and_then_the_summary() {
	// A pty from util-linux `script` stands in for a terminal, which turns the progress on.
	let have_script = Command::new("script")
		.arg("--version")
		.output()
		.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("util-linux"));
	if !have_script {
		eprintln!("skipping: needs `script` from util-linux");
		return;
	}
	let Some(input) = make_video("stream-tty.mp4", 20) else { return };
	let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-tty.cvid");
	let command = format!(
		"stty rows 24 cols 100; exec '{}' encode '{}' -o '{}' --cols 40 --rows 12",
		env!("CARGO_BIN_EXE_clivid"),
		input.display(),
		output.display()
	);
	let result = Command::new("script")
		.args(["-qec", &command, "/dev/null"])
		// indicatif draws nothing for an unset or `dumb` TERM, which is what CI has.
		.env("TERM", "xterm")
		.stdin(Stdio::null())
		.output()
		.unwrap();
	assert!(result.status.success());
	let text = String::from_utf8_lossy(&result.stdout);
	assert!(text.contains("reading"), "{text:?}");
	assert!(text.contains("encoding"), "{text:?}");
	assert!(text.contains("wrote "), "{text:?}");
	assert!(text.contains("read 200 frames"), "{text:?}");
}
