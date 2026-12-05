//! Helpers shared by the integration tests that need `ffmpeg`. Each test file includes this
//! with `mod common;`, so it is not a test target of its own.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A `seconds`-long, 10 fps, 160x90 color test pattern written to the target directory, or
/// `None` (with a note) when `ffmpeg` is missing so that the test can skip itself.
pub fn make_test_video(name: &str, seconds: u32) -> Option<PathBuf> {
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
