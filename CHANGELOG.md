# Changelog

All notable changes are listed here, breaking changes first. Before 1.0 a breaking change raises the minor number. The `.cvid` format has its own rules, described in the README.

## Unreleased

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
