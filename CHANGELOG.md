# Changelog

All notable changes are listed here, breaking changes first. Before 1.0 a breaking change raises the minor number. The `.cvid` format has its own rules, described in the README.

## 0.2.0 - 2026-12-24

### Breaking

- Compression is chosen with the new `Compression` enum (`None`, `Lz4`, `Zstd`) instead of a flag. `Writer::lz4(bool)` is replaced by `Writer::compression(Compression) -> Result<Self>`, which fails with `Error::FeatureDisabled` when the build cannot write the method. The `lz4: bool` field and setter of `EncodeOptions` and `WriteOptions` are replaced by `compression` and `zstd_level`. Migrate `.lz4(true)` to `.compression(Compression::Lz4)`.
- `Video::is_compressed` is true for any compression method. Use the new `Video::compression` to tell which.
- The `cli` feature now implies `zstd-write`, so building the `clivid` executable needs a C compiler.
- The CLI's `--lz4` and `--no-lz4` are replaced by `--compress none|lz4|zstd`, and the `include_video!` setting `lz4 = true` by `compression = "lz4"`. The old spellings are removed. `clivid info` names the method (`zstd:` instead of `lz4:`).
- The `image` crate is no longer part of the public API, so it can be upgraded without a breaking release. `encode::RgbaFrame` (RGBA bytes, a size and a delay) replaces `(RgbaImage, u16)` and `source::TimedFrame`: `encode(&[RgbaFrame], ..)`, `Encoder::new(.., samples of RgbaFrame, ..)` and `Encoder::push(&RgbaFrame)` (the delay is the frame's own). `source::load` and `load_from_reader` return `Result<_, LoadError>` instead of `image::ImageResult`, and `LoadError::Image(image::ImageError)` is now `LoadError::Decode(Box<dyn Error + Send + Sync>)`. `LoadError` also reports its cause through `Error::source`. Migrate with `RgbaFrame::new(img.width(), img.height(), img.into_raw(), delay_ms)?`, which does not copy the pixels.
- Spans of time are `Duration`: `Clip::trim_time(start, end)`, `Clip::duration()` (replacing `duration_ms()`), and `source::VideoOptions::start` and `duration` (they were `f64` seconds). Per-frame delays are still whole milliseconds, as in the file.
- `encode::resize` returns a `Result`. A zero `max_cols` or `max_rows` (which used to count as 1) and a clip with no cells are `Error::InvalidOption`, and the clip is left as it was.
- `Paint`, `ColorDepth`, `Dither`, `LoadError`, `FrameKind` and `Styled` are `#[non_exhaustive]`, so later versions can add to them. A `match` on one of the enums needs a wildcard arm.
- `Header::flags` is no longer public. Use `Video::compression` instead of reading the raw flag bits.

### Added

- zstd compression, which makes files 20 to 50 percentage points smaller than LZ4 on the clips measured (see the README). A header flag (bit 2) marks it; the format version stays 1, and older readers reject such a file as having unknown flags. Files that do not use it are unchanged byte for byte.
- Feature `zstd` reads zstd files with the pure Rust `ruzstd`. Feature `zstd-write` writes them with the C `zstd` crate. `encode` does not imply either, so it needs no C compiler.
- `clivid encode --compress zstd --zstd-level N` and `clivid edit --compress ...`; `edit` keeps the input's method by default.
- `include_video!` takes `compression = "none" | "lz4" | "zstd"` and `zstd_level`. `compression = "zstd"` needs clivid-macros's `zstd` feature.
- `format::DEFAULT_ZSTD_LEVEL` (19), `Writer::zstd_level`, and golden files for zstd. `Compression` implements `Display` and `FromStr` and has `ALL`, like `Mode`.
- `encode::RgbaFrame` (see Breaking).
- A zstd file can no longer make the reader reserve more memory than its data can plausibly fill.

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
- `clivid encode` shows progress on stderr when it is a terminal: frames read, a palette step, then a bar with a time estimate. Nothing changes when stderr is redirected. The `cli` feature now depends on `indicatif`.
- `encode::Encoder` encodes frames one at a time, choosing the palette from sample frames first. `source::stream_video` and `source::VideoFrames` give a video's frames as `ffmpeg` produces them, and `source::is_image` tells images from video. `encode::encode` and `load_auto` keep their signatures.
- `Video::stored_frame_data_len` gives the size of the frame data as the file stores it (the LZ4 size for a compressed file).
- `clivid encode` on a video reads it twice and does not hold its frames in memory (12000 frames of octant 120x40 took 156 MiB instead of 2914 MiB). The palette of a video longer than 256 frames is chosen from a spread of 256 of its frames.
