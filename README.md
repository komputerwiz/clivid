# clivid

Encode images, animated GIFs and video into a compact format, and play them back as color text in a terminal.

clivid draws pictures out of Unicode block, sextant, octant and braille characters, with truecolor, 256-color, 16-color and monochrome fallbacks. Conversion happens ahead of time, so playback is cheap: a player only decodes cells and writes them out. That makes it suitable for embedding a short animation in a binary, for example as an easter egg in a TUI.

## Contents

- [Quick start](#quick-start)
- [Render modes](#render-modes)
- [Command line](#command-line)
- [Editing a file](#editing-a-file)
- [Embedding in an application](#embedding-in-an-application)
- [Compile-time embedding with `include_video!`](#compile-time-embedding-with-include_video)
- [Color depth](#color-depth)
- [Cargo features](#cargo-features)
- [The `.cvid` format](#the-cvid-format)
- [Versioning](#versioning)
- [Limitations](#limitations)
- [Development](#development)
- [License](#license)

## Quick start

```sh
# Build the command line tool.
cargo build --release --features cli

# Convert an image, animated GIF, or (with ffmpeg installed) a video.
target/release/clivid encode clip.mp4 -o clip.cvid --cols 80 --rows 24 --fps 12

# Play it. Press q, Esc or Ctrl-C to quit.
target/release/clivid play clip.cvid

# Show what is inside.
target/release/clivid info clip.cvid

# Change it later: keep seconds 2 to 5, double the speed, drop to 8 fps.
target/release/clivid edit clip.cvid -o short.cvid --start 2 --end 5 --speed 2 --fps 8
```

## Render modes

Each terminal cell shows a glyph, a foreground color and a background color. A mode decides how many sub-pixels a cell is divided into. Pick one with `--mode`.

| Mode | Sub-pixels per cell | Colors per cell | Notes |
|---|---|---|---|
| `half` (default) | 1x2 | 2 | Every pixel is exact. Works in any terminal font. |
| `quadrant` | 2x2 | 2 | Works in any terminal font. |
| `sextant` | 2x3 | 2 | Needs a font with Unicode 13 "Symbols for Legacy Computing". |
| `octant` | 2x4 | 2 | Highest resolution. Needs a font with Unicode 16 octants, which few fonts have yet. |
| `braille` | 2x4 | 1 | Dithered dots over a black background. |
| `ascii` | 1x1 | 1 | One character per pixel, chosen by brightness. |

For the two-color modes the encoder looks at the sub-pixels in each cell and picks the glyph and the two colors that minimize squared color error. Braille runs error-diffusion dithering (`--dither`, with ten kernels including Floyd-Steinberg and Atkinson) and colors each cell by the mean of its lit pixels.

If glyphs show up as empty boxes, your font lacks them. Use `half` or `quadrant`, or try a font with better coverage.

## Command line

```text
clivid encode <INPUT> -o <OUTPUT> [options]
clivid edit <INPUT> -o <OUTPUT> [options]
clivid play <FILE> [options]
clivid info <FILE>
```

`encode` options:

| Option | Meaning | Default |
|---|---|---|
| `--mode` | Render mode, see above | `half` |
| `--cols`, `--rows` | Maximum size in terminal cells. The picture keeps its aspect ratio, assuming a cell is twice as tall as it is wide | 80, 24 |
| `--colors` | Palette size, 2 to 256 | 256 |
| `--loops` | Times to play by default, 0 for forever | 0 |
| `--compress` | Compress the frames: `none`, `lz4` or `zstd` (see [Cargo features](#cargo-features)) | `none` |
| `--zstd-level` | zstd level, 1 to 22. Higher is smaller and slower to encode; decoding costs the same | 19 |
| `--keyframe-interval` | Frames between full key frames | 60 |
| `--fps` | Video only: frames per second to sample | 10 |
| `--start`, `--duration` | Video only: seconds to skip and to keep | whole video |
| `--dither` | Braille only: `none`, `floyd-steinberg`, `stucki`, `atkinson`, `jjn`, `burkes`, `sierra`, `sierra-2`, `sierra-lite`, `fan` | `floyd-steinberg` |
| `--threshold` | Braille only: brightness (0-255) above which a dot is lit | 127 |
| `--invert` | Braille: light dark pixels instead of bright ones. Ascii: reverse the ramp | off |

`play` options never change the file. Times are seconds on the video's own timeline, whatever `--speed` is:

| Option | Meaning | Default |
|---|---|---|
| `--loops` | Times to play, 0 for forever | the file's setting |
| `--start` | Second at which to begin | 0 |
| `--duration`, `--end` | Seconds to play from `--start`, or the second at which to stop. A range past the end is cut there | to the end |
| `--speed` | Play this many times as fast (`0.5` is half speed) | 1 |
| `--max-fps` | Redraw at most this many times per second, for slow terminals | no limit |
| `--colors` | `truecolor`, `256`, `16` or `mono` | detected |
| `--inline` | Draw below the prompt instead of full-screen, and leave the last frame there. The terminal must be at least as large as the video | off |

With a range, each loop repeats just that range. `--max-fps` only limits drawing: every frame is still decoded on time, so the video keeps its speed and a slow terminal simply shows fewer of the frames. It differs from `edit --fps`, which removes frames from the file.

While playing: `q`, Esc or Ctrl-C quit; space pauses; Left and Right seek 5 seconds (within the range); `+` and `-` change the speed by a quarter; `0` resets the speed; `r` restarts.

Inputs:

- PNG, JPEG and GIF are read directly. Animated GIFs keep every frame and its delay.
- Anything else is treated as video and decoded by running `ffmpeg`, which must be on `PATH`. `ffmpeg` also handles rotation metadata and scales frames to the output size. A video is read twice: a first pass picks the palette from up to 256 frames spread over the whole video, and a second encodes each frame as it arrives, so memory stays small however long the video is. For a video of up to 256 frames the output is the same as encoding every frame at once. Images and GIFs are encoded as before.

## Editing a file

`edit` changes an existing `.cvid` file without the original source. It decodes every frame, applies the edits and writes a new file, so it never changes the input. The edits are always applied in this order, whatever order the options are given:

1. Trim, on the original timeline: `--start`, `--end`, `--duration` (seconds) or `--start-frame`, `--frame-count`. The two kinds cannot be mixed. A frame that straddles a boundary is kept with a shortened delay.
2. `--speed X` plays `X` times as fast by scaling every delay (`0.5` is half speed). No frames are dropped.
3. `--fps F` drops frames so that at most about `F` are shown per second. A frame is kept if it is on screen at one of the ticks `0, 1/F, 2/F, ...` seconds, and the time of dropped frames goes to the frame before them, so the duration does not change. A file already at or below `F` is left alone. It runs after `--speed`, so the rate is that of the sped-up video.
4. `--crop COLSxROWS+X+Y` keeps a block of cells, counted from the top left.
5. `--cols N` and/or `--rows N` resize to fit, keeping the aspect ratio. Frames are drawn back to sub-pixels, scaled and fitted to cells again using the file's existing palette, so no new colors appear. Resizing can enlarge, but it cannot add detail the cells did not hold. For braille and ascii files, pass the same `--dither`, `--threshold` and `--invert` that were used to encode, because the file does not record them.
6. `--loops N` sets the default number of plays (0 for forever). Frames are not repeated in the file.

The output is compressed the way the input was; `--compress` and `--zstd-level` override that. Palette entries that no cell uses any more are dropped. `--keyframe-interval` works as in `encode`. Every edit is lossy in the sense that the file is written again, but trimming, speed, crop and loops copy cells exactly.

## Embedding in an application

Depend on clivid with only the features you need. With no features at all it has no dependencies; it can read a `.cvid` and give you cells to draw.

```toml
[dependencies]
clivid = { version = "0.2", features = ["ratatui"] }
```

### ratatui

The `ratatui` feature provides a stateful widget. It is built on `ratatui-core` 0.1, the version shared with `ratatui` 0.30.

```rust,ignore
static EGG: &[u8] = include_bytes!("egg.cvid");

let video = clivid::Video::parse(EGG)?;
let widget = clivid::ratatui::VideoWidget::new(&video);
let mut playback = clivid::Playback::new(&video)?;

// Each pass through your draw loop:
playback.tick(&video, last_tick.elapsed())?;
terminal.draw(|frame| frame.render_stateful_widget(&widget, area, &mut playback))?;
```

`examples/ratatui_egg.rs` is a complete runnable version:

```sh
cargo run --example ratatui_egg --features ratatui
```

The widget centers the picture in the area it is given, crops it if the area is too small, and leaves cells outside the picture alone. `VideoWidget::size()` reports the picture size so you can lay out an area that fits.

### Another UI toolkit or ratatui version

`Playback` and `Painter` do not depend on any UI crate:

- `Playback` owns timing: call `tick` with the time since the last call. It handles frame delays, looping (`set_loops`), pause and restart, and holds the last frame when it finishes.
- `Playback::with_options(&video, &PlaybackOptions::default().speed(2.0))` overrides what the file says without editing it: `loops`, a `start` and `duration` range that loops repeat, a `speed`, and a `max_fps` limit on how often `tick` reports a changed picture. `set_speed`, `set_max_fps`, `set_range` and `set_loops` change them later.
- `seek(&video, position)` jumps to a time on the video's timeline, decoding from the nearest key frame. `position()`, `duration()` and `range()` report where playback is, for a progress bar. `tick_with`, `seek_with` and `restart_with` also tell you which cells changed, so you can redraw only those; `until_next_change()` says how long you may sleep.
- `Painter::new(&video, depth).style(cell)` turns a stored cell into a character plus foreground and background colors at the chosen color depth.

An adapter for another toolkit is a loop over `playback.decoder().cell(col, row)`.

### Options

The option structs (`EncodeOptions`, `PlaybackOptions`, `PlayOptions`, `WriteOptions`, `source::VideoOptions`) are `#[non_exhaustive]`, so a new field is never a breaking change. Start from `Default::default()` and chain the setter named after each field; the fields stay public to read.

```rust
use clivid::{Compression, Mode, encode::EncodeOptions};

let opts = EncodeOptions::default().mode(Mode::Octant).max_cols(100).max_rows(30).compression(Compression::Lz4);
```

`Clip`, `ClipFrame` and `Header` are `#[non_exhaustive]` too. Make a clip with `Clip::new` and `ClipFrame::new`, or with `Clip::from_video`; the fields of a `Clip` can be changed in place, as long as every frame keeps `cols * rows` cells.

### Encoding a long video

Source frames are `encode::RgbaFrame`s: RGBA bytes with a size and a delay, built with `RgbaFrame::new` from your own pixels or read by the `source` functions. The `image` crate is used inside the encoder but is not part of clivid's API, so it can be upgraded without a breaking release.

`encode::encode` takes every frame at once. To encode frames as they arrive, build an `encode::Encoder` and push them one at a time. The palette is written at the start of the file, so it has to be chosen first, from sample frames you pass to `Encoder::new`: all of them for a short clip, or an even spread of a long one. `source::stream_video` gives the frames of a video as `ffmpeg` produces them, which suits both passes. `clivid encode` does exactly this; see `encode_video` in `src/main.rs`.

### Standalone terminal player

The `term` feature provides `clivid::player::term::play`, the player used by the CLI. `PlayOptions` holds a `PlaybackOptions` (see above), the color depth and `inline`. It draws only changed cells, wraps each frame in synchronized-output escapes to avoid tearing, skips drawing when it falls behind, and restores the terminal on exit or panic.

## Compile-time embedding with `include_video!`

The `clivid-macros` crate converts a source file while your crate compiles, so you can keep an `.mp4` or `.gif` in the repository instead of a pre-built `.cvid`.

```toml
[dependencies]
clivid = { version = "0.2", features = ["ratatui"] }
clivid-macros = "0.2"
```

```rust,ignore
static EGG: &[u8] = clivid_macros::include_video!(
	"assets/egg.mp4",
	mode = "octant",
	cols = 40,
	rows = 12,
	fps = 12,
	colors = 64,
	loops = 1,
);

let video = clivid::Video::parse(EGG)?;
```

- The first argument is the source path. Relative paths resolve from your crate's `Cargo.toml` directory. Editing the source file rebuilds the crate, and the source itself is not linked into your binary.
- The settings are the same as the `encode` options: `mode`, `cols`, `rows`, `colors`, `compression`, `zstd_level`, `loops`, `keyframe_interval`, `fps`, `start`, `duration`, `dither`, `threshold`, `invert`.
- Mistakes are compile errors that point at the path, setting name or value.
- `compression` is `"none"`, `"lz4"` or `"zstd"` and defaults to `"none"`, so the output reads with clivid's default features. A compressed file needs clivid's `lz4` or `zstd` feature in your crate to read.
- `compression = "zstd"` also needs clivid-macros's own `zstd` feature, because the encoder runs inside the compiler and writes zstd with the C library (it builds with a C compiler). Reading zstd, in your crate, is pure Rust.
- Video input needs `ffmpeg` on `PATH` at compile time. The encoder runs inside the compiler, so a debug build can be slow on video. Optimizing build scripts and proc-macros helps:

```toml
[profile.dev.build-override]
opt-level = 3
```

## Color depth

Files store 24-bit palette colors. At playback the color depth is detected from the environment:

| Condition | Depth |
|---|---|
| `NO_COLOR` set and non-empty, or `TERM=dumb` | mono |
| `COLORTERM` is `truecolor` or `24bit`, or `TERM` contains `direct` | truecolor |
| Apple Terminal, or `TERM` contains `256color` | 256 colors |
| anything else | 16 colors |

Override it with `clivid play --colors ...` or `VideoWidget::with_depth`. Colors are mapped to the xterm 256 palette (color cube or gray ramp, skipping the theme-dependent first 16) or to the 16 ANSI colors using a perceptual distance.

In mono mode each sub-pixel is thresholded on brightness and drawn lit or unlit, so shapes survive without color. Mono assumes light text on a dark background. For a good monochrome picture, encode with `--mode braille`, which dithers.

## Cargo features

| Feature | Adds | Dependencies |
|---|---|---|
| (none) | Reading `.cvid`, `Playback`, `Painter`, `Writer` | none |
| `term` | Full-screen terminal player | `crossterm` |
| `ratatui` | `VideoWidget` | `ratatui-core` |
| `lz4` | Reading and writing LZ4-compressed files | `lz4_flex` (pure Rust) |
| `zstd` | Reading zstd-compressed files | `ruzstd` (pure Rust) |
| `zstd-write` | Writing zstd-compressed files. Implies `zstd` | `zstd` (the C library, so it needs a C compiler to build) |
| `encode` | `clivid::encode`: image, GIF and video to `.cvid`. Implies `lz4`, so it writes LZ4 but not zstd | `image` |
| `cli` | The `clivid` executable. Implies `encode`, `term` and `zstd-write` | `clap`, `indicatif` |

zstd makes files much smaller than LZ4 because it also entropy-codes what is left after matching repeats, which is most of what noisy footage has. Compression helps most on flat or smooth content and least on noisy footage. Measured on 70x22-cell encodes of 4 second synthetic clips, compared with the uncompressed file (LZ4 / zstd at the default level 19):

| Content | `half` | `octant` | `braille` |
|---|---|---|---|
| Detailed animation (Mandelbrot zoom) | -28% / -52% | -10% / -40% | -37% / -56% |
| Flat shapes (test pattern) | -35% / -58% | -19% / -44% | -43% / -61% |
| Smooth gradient animation | -50% / -67% | -40% / -60% | -40% / -57% |

A 70-frame 80x20 half-block clip of real footage went from 231,723 bytes to 116,529 with LZ4 and 55,322 with zstd. Level 3 is 4 to 11 percentage points larger than level 19, and level 22 gained nothing over 19 on these files. Only the writer pays for a higher level: compressing these clips took 35 to 70 ms at any level.

Which one to use: zstd for anything you ship or embed, since a file is decoded once and size is what is left to save. LZ4 when you cannot have `ruzstd` as a dependency or need the encoder without a C compiler. Reading either is pure Rust.

A compressed file is decompressed once when it is parsed, so it uses memory for the decompressed frames. An uncompressed file is used in place from the bytes you give it.

## The `.cvid` format

All integers are little endian.

```text
Header (21 bytes)
	magic "CVID", version u8 (1), mode u8, cols u16, rows u16, frame_count u32,
	default_delay_ms u16, loop_count u16 (0 = forever), palette_len u16, flags u8
	mode: 0 half, 1 quadrant, 2 braille, 3 ascii, 4 sextant, 5 octant
	flags: bit 0 = frame data is LZ4 compressed, bit 1 = cells are stored as planes,
		bit 2 = frame data is zstd compressed (never together with bit 0)
Palette
	palette_len x (r, g, b), at most 256 entries
Frame data
	if bit 0: u32 uncompressed length, then one LZ4 block
	if bit 2: u32 uncompressed length, then one zstd frame
	frames, each:
		delay_ms u16 (0 = use default), kind u8 (0 key, 1 delta), payload_len u32, payload
Key frame payload
	cols * rows cells, row by row
Delta frame payload
	repeated: skip u16, count u16, then count cells
Cell
	glyph u8, fg u8, bg u8 (palette indices)
	with bit 1 set, each key frame and each run of cells is stored as all glyphs, then all fg, then all bg
```

- `glyph` is a bitmask of the sub-pixels drawn in the foreground color, in the bit order given by `Mode::bit`. For `ascii` it is an index into the ramp ` .:-=+*#%@`, clamped to the last entry. A palette index past the end of the palette is black.
- A delay of 0 means `default_delay_ms`; players treat anything under 1 ms as 1 ms.
- A run's `skip` counts unchanged cells since the end of the previous run (or the start of the grid). Runs only move forward and stay inside the grid. A run with `count` 0 only skips, which is how a gap longer than 65535 cells is covered; readers must accept it.
- The first frame is always a key frame. The writer inserts another every `--keyframe-interval` frames and whenever a delta would be larger than a key frame. Bytes after the last frame are ignored.
- Writers set bit 1 together with bit 0 or bit 2, because planes compress much better than interleaved cells. A reader handles each flag on its own, except that a file with bits 0 and 2 both set is corrupt. Readers that predate bit 2 reject a zstd file as having unknown flags.

### Compatibility

A new release reads every file an earlier release wrote; the files in `tests/golden/` check this. Changes to the format are made by adding something, never by changing what a file means:

- An optional feature gets a new header flag. Readers reject flags they do not know, so a flag is only set when the file needs it, and an older reader fails with an error instead of misreading.
- A new render mode takes the next mode value. Older readers reject such a file with `UnknownMode`.
- The version byte (1 now) changes only for a layout that older readers cannot skip over, and the reader for the old version stays.

## Versioning

clivid follows semantic versioning. Before 1.0, a breaking change raises the minor number (0.1 to 0.2). The public API is everything `pub` in the library, the CLI's options and exit codes, the cargo feature names and the file format; the format has its own rules (see [Compatibility](#compatibility)).

- **Minimum Rust version.** 1.89, set by what the newest dependencies need and checked in CI. The library features come first: the `cli` feature is an application, so it may require a newer toolchain than the library does. Raising it is a breaking change before 1.0 and a minor release after.
- **`ratatui-core`.** `VideoWidget` implements the `StatefulWidget` trait of `ratatui-core` 0.1 (shared with `ratatui` 0.30), and the `ratatui` feature stays on that version. Support for a newer `ratatui-core` is added next to it as a new feature that implements the new trait for the same widget, so using a newer ratatui is never a breaking change. Dropping an old `ratatui-core` version would be one (a minor release before 1.0, a major one after). A project on any other ratatui version can build its own adapter from `Playback` and `Painter`.
- **The `image` crate** is used inside the encoder but is not in the public API (`encode::RgbaFrame` is the picture type), so upgrading it is not a breaking change.
- **Both crates move together.** `clivid-macros` is released with the same version number as `clivid`.

## Limitations

- Text cells only. There is no Kitty, iTerm2 or Sixel image support, so resolution is limited to the sub-pixels of a cell.
- No audio.
- Seeking costs up to one key-frame interval of decoding, and only goes to a time, not to a frame number or a marker.
- `encode::encode` holds all frames in memory, which is fine for short clips. For a long one, use `Encoder` (below), as `clivid encode` does for video. The palette of a video longer than 256 frames comes from a spread of its frames, so a color that appears only in between is matched to the nearest palette entry.
- Video pixel aspect ratio metadata is ignored.
- Mono assumes light text on a dark background.
- Sextant and octant glyphs need terminal fonts that include them.

## Development

```sh
# Everything, including the macro crate.
cargo test --workspace --all-features

# The dependency-free core on its own.
cargo test --no-default-features
```

The video tests run real `ffmpeg` and skip themselves when it is missing. Everything is also tested with and without the `lz4`, `zstd` and `zstd-write` features.

The sample animation in `examples/assets/egg.cvid` is a generated test pattern; the commands that made it are in `examples/ratatui_egg.rs`.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
