use clivid::{Cell, Error, Mode, Playback, PlaybackOptions, Rgb, Video, Writer};
use std::time::Duration;

const MS: fn(u64) -> Duration = Duration::from_millis;

/// A 1x1 video of `delays.len()` frames; frame i has glyph i and delay `delays[i]`.
fn video_bytes(delays: &[u16], loops: u16) -> Vec<u8> {
	let mut w = Writer::new(Mode::Braille, 1, 1, vec![Rgb::new(0, 0, 0)], 100).unwrap().loop_count(loops);
	for (i, &d) in delays.iter().enumerate() {
		w.push_frame(&[Cell { glyph: i as u8 + 1, fg: 0, bg: 0 }], d).unwrap();
	}
	w.finish()
}

fn glyph(p: &Playback) -> u8 {
	p.decoder().cell(0, 0).glyph
}

#[test]
fn frames_advance_on_their_delays() {
	let bytes = video_bytes(&[100, 200, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	assert_eq!((p.frame_index(), glyph(&p)), (0, 1));

	assert!(!p.tick(&video, MS(99)).unwrap());
	assert_eq!(p.frame_index(), 0);
	assert!(p.tick(&video, MS(1)).unwrap());
	assert_eq!((p.frame_index(), glyph(&p)), (1, 2));

	// Frame 2 lasts 200ms.
	assert!(!p.tick(&video, MS(199)).unwrap());
	assert!(p.tick(&video, MS(1)).unwrap());
	assert_eq!((p.frame_index(), glyph(&p)), (2, 3));
}

#[test]
fn a_long_tick_skips_ahead_and_leftover_time_carries_over() {
	let bytes = video_bytes(&[100, 100, 100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();

	assert!(p.tick(&video, MS(250)).unwrap());
	assert_eq!(p.frame_index(), 2);
	// 50ms was left over, so another 50ms is enough for the next frame.
	assert!(p.tick(&video, MS(50)).unwrap());
	assert_eq!(p.frame_index(), 3);
}

#[test]
fn loops_forever_by_default() {
	let bytes = video_bytes(&[100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();

	p.tick(&video, MS(200)).unwrap(); // past the end: wraps to the start
	assert_eq!((p.frame_index(), glyph(&p)), (0, 1));
	assert!(!p.is_finished());
	p.tick(&video, MS(10_000)).unwrap();
	assert!(!p.is_finished());
	assert!(p.frame_index() < 2);
}

#[test]
fn stops_on_the_last_frame_after_the_loop_count() {
	let bytes = video_bytes(&[100, 100], 2);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();

	p.tick(&video, MS(200)).unwrap(); // first loop done, second begins
	assert!(!p.is_finished());
	assert_eq!(p.frame_index(), 0);

	// The last frame is on screen from 300ms to 400ms; playback ends when its time is up.
	p.tick(&video, MS(150)).unwrap();
	assert!(!p.is_finished());
	assert_eq!((p.frame_index(), glyph(&p)), (1, 2));
	p.tick(&video, MS(50)).unwrap();
	assert!(p.is_finished());
	assert_eq!((p.frame_index(), glyph(&p)), (1, 2)); // the last frame stays on screen
	assert!(!p.tick(&video, MS(1000)).unwrap());
}

#[test]
fn set_loops_overrides_the_file() {
	let bytes = video_bytes(&[100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	p.set_loops(1);
	p.tick(&video, MS(300)).unwrap();
	assert!(p.is_finished());
}

#[test]
fn pause_and_restart() {
	let bytes = video_bytes(&[100, 100, 100], 1);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();

	p.set_paused(true);
	assert!(p.is_paused());
	assert!(!p.tick(&video, MS(1000)).unwrap());
	assert_eq!(p.frame_index(), 0);
	p.set_paused(false);
	p.tick(&video, MS(1000)).unwrap();
	assert!(p.is_finished());

	p.restart(&video).unwrap();
	assert!(!p.is_finished());
	assert_eq!((p.frame_index(), glyph(&p)), (0, 1));
	p.tick(&video, MS(100)).unwrap();
	assert_eq!(glyph(&p), 2);
}

#[test]
fn zero_delay_frames_do_not_hang() {
	// Frame delay 0 means "use the default"; a default of 0 must not spin forever.
	let mut w = Writer::new(Mode::Braille, 1, 1, vec![Rgb::default()], 0).unwrap();
	for g in 1..=3u8 {
		w.push_frame(&[Cell { glyph: g, fg: 0, bg: 0 }], 0).unwrap();
	}
	let bytes = w.finish();
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	p.tick(&video, MS(10)).unwrap();
	assert!(p.frame_index() < 3);
}

#[test]
fn empty_video_is_finished() {
	let bytes = Writer::new(Mode::Ascii, 2, 2, vec![Rgb::default()], 100).unwrap().finish();
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	assert!(p.is_finished());
	assert!(!p.tick(&video, MS(100)).unwrap());
}

#[test]
fn delta_frames_accumulate_correctly_across_ticks_and_loops() {
	// 4 cells; each frame changes one cell, so frames after the first are deltas.
	let mut w = Writer::new(Mode::Braille, 2, 2, vec![Rgb::default()], 50).unwrap();
	let mut grid = vec![Cell::default(); 4];
	let mut expected = Vec::new();
	for i in 0..4 {
		grid[i].glyph = 9;
		w.push_frame(&grid, 0).unwrap();
		expected.push(grid.clone());
	}
	let bytes = w.finish();
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	for lap in 0..3 {
		for (i, want) in expected.iter().enumerate() {
			assert_eq!(p.decoder().cells(), want.as_slice(), "lap {lap} frame {i}");
			p.tick(&video, MS(50)).unwrap();
		}
	}
}

#[test]
fn a_huge_tick_on_an_endless_loop_is_cut_short() {
	let bytes = video_bytes(&[10; 50], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	let started = std::time::Instant::now();
	for _ in 0..1000 {
		p.tick(&video, Duration::from_secs(3600)).unwrap();
	}
	assert!(started.elapsed() < Duration::from_secs(2));
	assert!(!p.is_finished());
	assert!((1..=50).contains(&glyph(&p)));
	// Playback still advances normally afterward.
	let before = p.frame_index();
	p.tick(&video, MS(10)).unwrap();
	assert_ne!(p.frame_index(), before);
}

#[test]
fn a_huge_tick_still_finishes_a_counted_loop() {
	let bytes = video_bytes(&[100, 100], 1);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	p.tick(&video, Duration::from_secs(3600)).unwrap();
	assert!(p.is_finished());
}

fn opts(f: impl FnOnce(&mut PlaybackOptions)) -> PlaybackOptions {
	let mut o = PlaybackOptions::default();
	f(&mut o);
	o
}

#[test]
fn speed_scales_how_much_video_each_tick_covers() {
	let bytes = video_bytes(&[100, 100, 100], 0);
	let video = Video::parse(&bytes).unwrap();

	let mut fast = Playback::with_options(&video, &opts(|o| o.speed = 2.0)).unwrap();
	assert!(!fast.tick(&video, MS(49)).unwrap());
	assert!(fast.tick(&video, MS(1)).unwrap());
	assert_eq!(fast.frame_index(), 1);

	let mut slow = Playback::with_options(&video, &opts(|o| o.speed = 0.5)).unwrap();
	assert!(!slow.tick(&video, MS(199)).unwrap());
	assert!(slow.tick(&video, MS(1)).unwrap());
	assert_eq!(slow.frame_index(), 1);

	slow.set_speed(4.0).unwrap();
	assert_eq!(slow.speed(), 4.0);
	assert!(slow.tick(&video, MS(25)).unwrap());
	assert_eq!(slow.frame_index(), 2);
}

#[test]
fn a_range_starts_mid_frame_ends_mid_frame_and_loops_within_itself() {
	let bytes = video_bytes(&[100, 100, 100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	// The range is 150ms..350ms of the 400ms video.
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.duration) = (MS(150), Some(MS(200))))).unwrap();
	assert_eq!(p.range(), (MS(150), MS(350)));
	assert_eq!((p.frame_index(), glyph(&p), p.position()), (1, 2, MS(150)));
	assert_eq!(p.duration(), MS(400));

	// Only the last 50ms of frame 1 remain.
	assert!(!p.tick(&video, MS(49)).unwrap());
	assert!(p.tick(&video, MS(1)).unwrap());
	assert_eq!((p.frame_index(), p.position()), (2, MS(200)));
	assert!(p.tick(&video, MS(100)).unwrap());
	assert_eq!((p.frame_index(), p.position()), (3, MS(300)));

	// Frame 3 is cut after 50ms, and the loop returns to the middle of frame 1.
	assert!(!p.tick(&video, MS(49)).unwrap());
	assert!(p.tick(&video, MS(1)).unwrap());
	assert_eq!((p.frame_index(), glyph(&p), p.position()), (1, 2, MS(150)));
	assert!(!p.is_finished());
}

#[test]
fn a_counted_loop_plays_only_the_range() {
	let bytes = video_bytes(&[100, 100, 100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.duration, o.loops) = (MS(100), Some(MS(200)), Some(2)))).unwrap();
	p.tick(&video, MS(399)).unwrap();
	assert!(!p.is_finished());
	p.tick(&video, MS(1)).unwrap();
	assert!(p.is_finished());
	assert_eq!(glyph(&p), 3);
	assert_eq!(p.position(), MS(300));
}

#[test]
fn a_range_past_the_end_is_cut_to_the_video() {
	let bytes = video_bytes(&[100, 100], 1);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.duration) = (MS(150), Some(MS(10_000))))).unwrap();
	assert_eq!(p.range(), (MS(150), MS(200)));
	p.tick(&video, MS(50)).unwrap();
	assert!(p.is_finished());
}

#[test]
fn bad_options_are_rejected() {
	let bytes = video_bytes(&[100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let bad = |f: fn(&mut PlaybackOptions)| matches!(Playback::with_options(&video, &opts(f)), Err(Error::InvalidOption(_)));
	assert!(bad(|o| o.start = MS(200)));
	assert!(bad(|o| o.start = MS(5000)));
	assert!(bad(|o| o.duration = Some(Duration::ZERO)));
	assert!(bad(|o| o.speed = 0.0));
	assert!(bad(|o| o.speed = -1.0));
	assert!(bad(|o| o.speed = f64::NAN));
	assert!(bad(|o| o.speed = f64::INFINITY));
	assert!(bad(|o| o.max_fps = Some(0.0)));
	assert!(bad(|o| o.max_fps = Some(f64::NAN)));
	// Edge values that are fine.
	assert!(Playback::with_options(&video, &opts(|o| o.start = MS(199))).is_ok());
	assert!(Playback::with_options(&video, &opts(|o| o.speed = 1e-300)).is_ok());
	assert!(Playback::with_options(&video, &opts(|o| o.speed = 1e300)).is_ok());
}

/// A 2x2 video of `count` frames of `delay` ms; frame i sets cell i % 4 to glyph i + 1, so
/// every frame differs from the one before. Returns the bytes and the grid after each frame.
fn grid_video(count: usize, delay: u16, keyframe_interval: u32) -> (Vec<u8>, Vec<Vec<Cell>>) {
	let mut w = Writer::new(Mode::Braille, 2, 2, vec![Rgb::default()], delay).unwrap().keyframe_interval(keyframe_interval);
	let mut grid = vec![Cell::default(); 4];
	let mut grids = Vec::new();
	for i in 0..count {
		grid[i % 4].glyph = i as u8 + 1;
		w.push_frame(&grid, 0).unwrap();
		grids.push(grid.clone());
	}
	(w.finish(), grids)
}

#[test]
fn seeking_matches_a_straight_decode_from_every_position() {
	let (bytes, grids) = grid_video(20, 10, 3);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();

	// Jump around, forward and backward, including to the same place twice.
	for ms in [0u64, 95, 10, 199, 100, 101, 100, 5, 150, 149, 60, 0, 190] {
		p.seek(&video, MS(ms)).unwrap();
		let frame = (ms / 10) as usize;
		assert_eq!(p.decoder().cells(), grids[frame].as_slice(), "seek to {ms}ms");
		assert_eq!(p.frame_index(), frame);
		assert_eq!(p.position(), MS(ms));
	}

	// Playback carries on from the seek, with the time already spent in the frame.
	p.seek(&video, MS(35)).unwrap();
	assert!(!p.tick(&video, MS(4)).unwrap());
	assert!(p.tick(&video, MS(1)).unwrap());
	assert_eq!(p.decoder().cells(), grids[4].as_slice());
}

#[test]
fn seek_reports_every_cell_that_changed() {
	let (bytes, grids) = grid_video(20, 10, 3);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	let mut shown = grids[0].clone();
	for ms in [150u64, 20, 100, 170, 0, 101] {
		let mut dirty = [false; 4];
		p.seek_with(&video, MS(ms), |i| dirty[i] = true).unwrap();
		let now = p.decoder().cells();
		for (i, (old, new)) in shown.iter().zip(now).enumerate() {
			assert!(old == new || dirty[i], "cell {i} changed but was not reported, seeking to {ms}ms");
		}
		shown = now.to_vec();
	}
}

#[test]
fn seek_stays_inside_the_range_and_resumes_a_finished_playback() {
	let (bytes, grids) = grid_video(10, 10, 4);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.duration, o.loops) = (MS(30), Some(MS(40)), Some(1)))).unwrap();
	assert_eq!(p.position(), MS(30));

	p.seek(&video, MS(5)).unwrap();
	assert_eq!(p.position(), MS(30));
	assert_eq!(p.decoder().cells(), grids[3].as_slice());
	p.seek(&video, MS(5000)).unwrap();
	assert_eq!(p.position(), MS(69));
	assert_eq!(p.decoder().cells(), grids[6].as_slice());

	p.tick(&video, MS(1)).unwrap();
	assert!(p.is_finished());
	assert_eq!(p.position(), MS(70));
	p.seek(&video, MS(40)).unwrap();
	assert!(!p.is_finished());
	assert_eq!(p.decoder().cells(), grids[4].as_slice());
}

#[test]
fn a_loop_restores_the_start_of_the_range_and_reports_the_cells_that_changed() {
	let (bytes, grids) = grid_video(8, 10, 3);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.duration) = (MS(20), Some(MS(30))))).unwrap();
	assert_eq!(p.decoder().cells(), grids[2].as_slice());

	let mut dirty = [false; 4];
	let mut shown = p.decoder().cells().to_vec();
	for _ in 0..7 {
		p.tick_with(&video, MS(10), |i| dirty[i] = true).unwrap();
		for (i, (old, new)) in shown.iter().zip(p.decoder().cells()).enumerate() {
			assert!(old == new || dirty[i]);
		}
		shown = p.decoder().cells().to_vec();
		dirty.fill(false);
	}
	// 70ms into a 30ms range is 10ms into the second lap: frame 3.
	assert_eq!(p.decoder().cells(), grids[3].as_slice());
	assert_eq!(p.position(), MS(30));
}

#[test]
fn restart_returns_to_the_start_of_the_range() {
	let (bytes, grids) = grid_video(8, 10, 3);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.start, o.loops) = (MS(40), Some(1)))).unwrap();
	p.tick(&video, MS(1000)).unwrap();
	assert!(p.is_finished());

	let mut dirty = [false; 4];
	p.restart_with(&video, |i| dirty[i] = true).unwrap();
	assert!(!p.is_finished());
	assert_eq!((p.frame_index(), p.position()), (4, MS(40)));
	assert_eq!(p.decoder().cells(), grids[4].as_slice());
	assert!(dirty.iter().any(|&d| d));
}

#[test]
fn max_fps_limits_reported_changes_but_not_decoding() {
	let (bytes, _) = grid_video(40, 10, 8);
	let video = Video::parse(&bytes).unwrap();
	let mut limited = Playback::with_options(&video, &opts(|o| o.max_fps = Some(20.0))).unwrap();
	let mut free = Playback::new(&video).unwrap();

	let (mut reports, mut decoded) = (Vec::new(), 0usize);
	for step in 1..=30u64 {
		if limited.tick_with(&video, MS(10), |_| decoded += 1).unwrap() {
			reports.push(step * 10);
		}
		free.tick(&video, MS(10)).unwrap();
		// The decoder is always as far along as an unlimited playback.
		assert_eq!(limited.decoder().cells(), free.decoder().cells());
		assert_eq!(limited.position(), free.position());
	}
	// 20 fps is one report per 50ms: the first change at once, then every 50ms.
	assert_eq!(reports, [10, 60, 110, 160, 210, 260]);
	assert!(decoded >= 30, "every frame is decoded, got {decoded}");
}

#[test]
fn a_throttled_last_frame_is_still_reported_after_finishing() {
	let (bytes, _) = grid_video(3, 10, 8);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::with_options(&video, &opts(|o| (o.max_fps, o.loops) = (Some(10.0), Some(1)))).unwrap();
	assert!(p.tick(&video, MS(10)).unwrap()); // frame 1, reported at once
	assert!(!p.tick(&video, MS(20)).unwrap()); // frame 2 and the end: held back, 20ms since the last report
	assert!(p.is_finished());
	assert!(p.until_next_change().is_some());
	assert!(!p.tick(&video, MS(50)).unwrap());
	assert!(p.tick(&video, MS(30)).unwrap()); // 100ms since the last report
	assert_eq!(p.until_next_change(), None);
	assert!(!p.tick(&video, MS(1000)).unwrap());
}

#[test]
fn until_next_change_follows_speed_pause_and_throttle() {
	let bytes = video_bytes(&[100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	assert_eq!(p.until_next_change(), Some(MS(100)));
	p.tick(&video, MS(30)).unwrap();
	assert_eq!(p.until_next_change(), Some(MS(70)));
	p.set_speed(2.0).unwrap();
	assert_eq!(p.until_next_change(), Some(MS(35)));
	p.set_paused(true);
	assert_eq!(p.until_next_change(), None);
	p.set_paused(false);

	// A throttle of 5 fps (200ms) holds back even a due frame.
	let mut t = Playback::with_options(&video, &opts(|o| o.max_fps = Some(5.0))).unwrap();
	assert_eq!(t.until_next_change(), Some(MS(100)));
	assert!(t.tick(&video, MS(100)).unwrap());
	// The next frame is due in 100ms but may not be shown until 200ms after the last report.
	assert_eq!(t.until_next_change(), Some(MS(200)));
	t.tick(&video, MS(150)).unwrap(); // frame 0 again (looped), held back
	assert_eq!(t.until_next_change(), Some(MS(50)));
}

#[test]
fn position_tracks_loops() {
	let bytes = video_bytes(&[100, 100], 0);
	let video = Video::parse(&bytes).unwrap();
	let mut p = Playback::new(&video).unwrap();
	assert_eq!(p.position(), MS(0));
	p.tick(&video, MS(130)).unwrap();
	assert_eq!(p.position(), MS(130));
	p.tick(&video, MS(100)).unwrap(); // wraps at 200ms
	assert_eq!(p.position(), MS(30));
	assert_eq!(p.duration(), MS(200));
}
