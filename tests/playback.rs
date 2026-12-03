use clivid::{Cell, Mode, Playback, Rgb, Video, Writer};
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
