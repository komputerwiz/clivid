# Changelog

All notable changes are listed here, breaking changes first. Before 1.0 a breaking change raises the minor number. The `.cvid` format has its own rules, described in the README.

## Unreleased

### Added

- `clivid encode` shows progress on stderr when it is a terminal: frames read, a palette step, then a bar with a time estimate. Nothing changes when stderr is redirected. The `cli` feature now depends on `indicatif`.
- `encode::Encoder` encodes frames one at a time, choosing the palette from sample frames first. `source::stream_video` and `source::VideoFrames` give a video's frames as `ffmpeg` produces them, and `source::is_image` tells images from video. `encode::encode` and `load_auto` keep their signatures.
- `Video::stored_frame_data_len` gives the size of the frame data as the file stores it (the LZ4 size for a compressed file).

### Changed

- `clivid encode` on a video reads it twice and no longer holds its frames in memory: 12000 frames of octant 120x40 took 156 MiB instead of 2914 MiB. The palette of a video longer than 256 frames is chosen from a spread of 256 of its frames. Videos of up to 256 frames, images and GIFs produce the same bytes as before.

## 0.1.1 - 2026-12-05

The first published release (0.1.0 was never published). There are no earlier releases to break.

### Added

- The `.cvid` format: key and delta frames, a shared palette of up to 256 colors, optional LZ4 compression and planar cells. Golden files under `tests/golden/` keep it readable.
- Six render modes: half block, quadrant, sextant, octant, braille and ascii.
- `clivid` command line tool (feature `cli`): `encode` (images, GIF, and video through `ffmpeg`), `edit` (trim, speed, frame rate, crop, resize, loops), `play` and `info`.
- `Video`, `Decoder` and `Writer` for reading and writing files, and `Clip` for editing them.
- `Playback`: timing, looping, pause, range, speed, seek and a limit on redraws, independent of any UI toolkit.
- `Painter` and `ColorDepth`: truecolor, 256, 16 and mono output.
- `VideoWidget` for ratatui (feature `ratatui`) and a full-screen or inline terminal player (feature `term`).
- `include_video!` in the `clivid-macros` crate, which encodes a video while your crate compiles.
- Option structs (`EncodeOptions`, `PlaybackOptions`, `PlayOptions`, `WriteOptions`, `VideoOptions`) are `#[non_exhaustive]` and built with `Default` and setters.
