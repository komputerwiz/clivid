# clivid

Rust library, CLI and proc-macro for encoding images and video into a compact "cell" format (`.cvid`) and playing it back as color text in a terminal. See `README.md` for the user-facing description, CLI options and format spec. This file is for working on the code.

The intended first consumer is an easter egg in a separate ratatui project. That project is out of scope here and is handled in its own sessions.

## Commands

```sh
cargo test --workspace --all-features   # full suite
cargo fmt --all --check                 # formatting; run `cargo fmt --all` to fix
cargo clippy --workspace --all-features --all-targets -- -D warnings
cargo test --no-default-features        # core without optional dependencies
cargo build --features cli              # the clivid executable
cargo run --features cli -- encode in.gif -o out.cvid --mode half
cargo run --example ratatui_egg --features ratatui
```

Features: `term`, `ratatui`, `lz4`, `zstd` (reads, pure Rust `ruzstd`), `zstd-write` (implies `zstd`; writes with the C `zstd` crate), `encode` (implies `lz4`, not zstd), `cli` (implies `encode`, `term` and `zstd-write`). `clivid-macros` has its own `zstd` feature that turns on `clivid/zstd-write`. The default build has no dependencies and must stay that way. After changing anything that touches features, check `cargo build --no-default-features --features X` for each of them, since cfg gating mistakes only show up there. Warnings should stay at zero.

## Layout

```
src/
	cell.rs           Rgb, Cell, Mode: sub-pixel grids, bit order, glyph tables
	octants.rs        256-entry octant glyph table, built by a const fn
	edit.rs           Clip: a decoded video you can trim, retime, crop and rewrite (no dependencies)
	color.rs          ColorDepth detection, Paint, Painter (cell -> char + colors)
	playback.rs       Playback: toolkit-independent timing, looping, pause, range, speed, seek
	format/           .cvid container: header, zero-copy reader/Decoder, Writer
	encode/           [encode] RgbaFrame, Encoder, sources (image, GIF, streaming ffmpeg), fit, palette, dither, cell building
	player/term.rs    [term] crossterm player (full-screen or inline), driven by Playback
	ratatui.rs        [ratatui] VideoWidget over ratatui-core
	main.rs           [cli] clap front end, indicatif progress for encode
clivid-macros/      include_video! proc-macro (workspace member, depends on clivid)
tests/              integration tests (roundtrip, edit, playback, compression, video, stream, golden, player)
tests/common/       helpers shared by the tests that need ffmpeg (not a test target)
tests/golden/       committed .cvid files that must keep parsing to known cells
examples/           ratatui_egg.rs and its embedded sample asset
```

## Things that are easy to get wrong

- **Glyph bits.** For the two-color modes `Cell::glyph` is a bitmask of sub-pixels drawn in the foreground color. Use `Mode::bit(x, y)` for the bit index; the order differs per mode (braille uses Unicode dot numbering). Never hard-code bit positions.
- **The fit never sets the top bit.** `fitted_cells` in `encode/mod.rs` only tries masks whose highest bit is clear, because swapping fg and bg gives the same picture. A cell where only the bottom-right sub-pixel differs therefore has that sub-pixel in the background. Tests that build a pattern must keep the top bit clear.
- **Glyph counts.** `Mode::glyph_count()` is 256 for octant, which does not fit in a `u8`. Use `(count - 1) as u8` rather than `count as u8 - 1`.
- **Cell size in pixels.** Image fitting assumes a terminal cell is twice as tall as wide. `fit()` works in cells and each mode multiplies by its sub-pixel grid, so the output pixel size is always an exact multiple of the cell.
- **`Video` is not `Copy`.** It holds a `Cow` because a compressed file is decompressed at parse time. `frames()` and `frames_from()` borrow from the `Video`, not from the original bytes.
- **Compression implies planar cells.** `Writer::compression(Lz4 or Zstd)` also sets the planar flag (header flag bit 1) and must be called before `push_frame`. Planes are what make LZ4 effective; interleaved cells compressed to roughly nothing on real footage. For zstd, planes and interleaved cells came out within a few percent for half and octant, and planes were 7 to 22% smaller for braille, so zstd uses planes too. Readers handle each flag independently, except that LZ4 (bit 0) and zstd (bit 2) together is corrupt.
- **`Writer::compression` is fallible.** It returns `FeatureDisabled("lz4")` or `FeatureDisabled("zstd-write")` when the build cannot write the method, so every caller handles a `Result`. `encode` does not imply `zstd-write`, so `EncodeOptions` with `Compression::Zstd` fails there unless the feature is on. A file read needs `zstd` (`FeatureDisabled("zstd")`). The zstd level is not stored in the file, so `Video::compression()` cannot return it; it is a separate `zstd_level` option, clamped to 1 to 22.
- **zstd golden files are checked by cells.** libzstd's bytes can change between its versions, so `tests/golden.rs` checks that a zstd golden file parses to the known cells and that the writer's fresh output does too, but only compares bytes for the plain and LZ4 files.
- **Changing the format.** Update the doc comment in `src/format/mod.rs` (the authoritative description, including the compatibility policy), the section in `README.md`, and keep reading older files working. The golden files in `tests/golden/` must still parse; regenerating them is a format break. New header flags must be added to `KNOWN_FLAGS`, since the reader rejects unknown ones, and are only set when a file needs them. The version byte stays 1 until a layout change that old readers cannot skip. A new `Mode` takes the next value and makes older readers fail with `UnknownMode`.
- **Long skips in delta runs.** A run's skip is a `u16`, so `encode_delta` covers a longer gap of unchanged cells with empty runs (`skip = 65535, count = 0`). Readers must keep accepting zero-count runs.
- **Playback catch-up.** `Playback::tick` caps catch-up at 500 ms for endless loops only; counted loops still run to completion however large `dt` is. `frame_delay` clamps delays to at least 1 ms.
- **Minimum Rust version.** `rust-version` is 1.89, set by what the newest dependencies require (ratatui 0.30, `image` 0.25.10, `uuid`). Avoid features stabilized later. CI builds on 1.89 to enforce this. That promise is for the library features; `cli` is an application and may outgrow it (then make the 1.89 job build the library features only, since `rust-version` is per package). Lowering it means pinning older dependency versions.
- **`Decoder::apply_with` reports only cells whose value changed.** The grid starts as default cells, so consumers must treat the first frame as fully dirty (the player does this explicitly).
- **ratatui versions.** `VideoWidget` implements `StatefulWidget` from `ratatui-core` 0.1, which is what `ratatui` 0.30 uses, and `VideoState` is just `Playback`, so no ratatui type is in the widget's own signature. A host on another ratatui version needs its own adapter built from `Playback` and `Painter`, or, once it exists, the additive feature for that version (see Versioning).
- **`image` stays internal.** `encode::RgbaFrame` is the boundary: it wraps an `RgbaImage` in a private field and takes and returns raw bytes. Nothing `pub` may name a type from `image` (the `encode`-feature signatures, `LoadError::Decode`'s boxed error, and so on), or upgrading `image` becomes a breaking change. Check with `rg "image::|RgbaImage" src` over the `pub` lines.
- **`Error` stays `Clone + PartialEq + Eq`.** I/O errors belong in `encode::source::LoadError` and in `player::term::play`'s `io::Result`, never in `Error`; do not add an `Io` variant.
- **Proc-macro crate cycle.** `clivid-macros` depends on `clivid`, so it cannot be re-exported from `clivid`. Its option parsing and encoding live in plain functions (`apply_settings`, `build`) so they can be unit tested without the `proc_macro` API; only token parsing touches it.
- **Octant table.** `src/octants.rs` computes `OCTANTS` at compile time: the 230 "BLOCK OCTANT-..." characters (U+1CD00 to U+1CDE5) go to the patterns not covered by the 16 quadrant glyphs and 10 quarter blocks, in pattern order. A compile-time assert checks the count, so a wrong exception list fails the build. There is no generator script and no build script.
- **Editing works on `Clip`, not bytes.** `Clip::from_video` expands every frame to a full grid, and `to_bytes` chooses key and delta frames again. `ClipFrame::delay_ms` is a `u32` and never 0 (the file's 0 means "default", which `Frames` already resolves); `to_bytes` splits a delay over 65535 into repeated frames. `to_bytes` also drops unused palette entries, so cell indices change across a rewrite: compare colors, not indices, in tests.
- **Streaming video encode.** `Encoder::new` chooses the palette from sample frames before any frame is encoded, because `Writer` writes the palette at the start. `encode::encode` builds the same encoder through a private `start` that reuses its already scaled frames; a test checks that `Encoder` fed every frame gives the same bytes as `encode`. `clivid encode` reads a video twice (`encode_video` in `src/main.rs`): the first pass keeps a `Thinned` spread of at most 256 frames for the palette, so a video of 256 frames or fewer encodes byte for byte as before. Measured on 12000 frames of octant 120x40: peak memory 2914 MiB to 156 MiB, 74 s to 66 s, output 1.6% smaller.
- **Resize is in `encode`, not `edit`.** `encode::resize` rasterizes cells with `Mode::bit`, scales, and fits with the clip's palette. It sizes with `fit(cols, rows * 2)`, the same cell-is-twice-as-tall rule as encoding. Braille dither, threshold and invert are not stored in a file, so the caller has to supply them.
- **`limit_fps` keeps frames, not times.** A frame survives if a tick `k * 1000 / fps` falls inside it; frame 0 always survives and the total duration is preserved, with a dropped frame's time going to the kept frame before it. Frames shorter than a tick can therefore vanish even at an fps above the average rate.
- **Playback time is video time.** `Playback` works on the video's own timeline: `tick` multiplies `dt` by the speed, and `position`, `seek`, ranges and `until_next_change`'s inputs are all video time (only the last converts back to wall time). Delays in the file are never rescaled.
- **The range anchor.** `set_range` seeks to the start and snapshots the cells and position; every loop restores that snapshot rather than decoding again, reporting differing cells through `changed`. Restoring (and `seek`) can report a superset of the cells that differ, never fewer, so dirty tracking in a UI stays correct.
- **`max_fps` throttles reporting, not decoding.** `tick` still applies every due frame and calls `changed`; it only returns false until the interval has passed, and a held-back change (including the last frame after finishing) is reported later. A UI must keep its dirty cells until `tick` returns true. The terminal player does, and flushes them when playback finishes.
- **Seek needs a first key frame.** `seek` walks frame headers from the start and decodes from the last key frame at or before the target. `Writer` always makes the first frame a key frame; a file that does not is rejected as corrupt.
- **The terminal player ticks before it acts on a key.** Paused time must reach a paused `Playback` to be dropped; applying the unpause first plays the whole pause as one huge tick. Inline mode draws with relative cursor moves and returns to the picture's top-left after every render, because a pty (and some terminals) cannot answer a cursor position query and save/restore sequences also reset colors.

## Testing notes

- `tests/golden.rs` parses the files in `tests/golden/` and also checks that `Writer` still reproduces them byte for byte. A failure there means the format or the writer changed. If that was intended, regenerate with `cargo test --test golden --all-features -- --ignored regenerate` and treat it as a format change (see "Changing the format"). `long-skip-plain.cvid` is 216 KB because it needs a grid over 65535 cells.
- The video tests in `tests/video.rs` and `tests/stream.rs` run real `ffmpeg` and skip themselves when it is missing; they make their input with `tests/common`. `ffmpeg` is installed on the usual development machine.
- `tests/player.rs` (feature `cli`) drives `clivid play` through a pty made by util-linux `script` and checks the exit, the `q` and space keys, `--inline` and the too-small message from the escape sequences. It skips itself when `script` is not util-linux's. Its timing checks are deliberately loose, and it writes its test video once per process because the tests run in parallel.
- For anything else about the player, drive it through a pty by hand and inspect the escape sequences, for example:
	`(sleep 1; printf q) | script -q out.txt sh -c "stty rows 40 cols 100; exec target/debug/clivid play file.cvid --loops 1"`
	A pty with no size set reports 0x0, which triggers the "terminal too small" path, so always run `stty rows R cols C` first.
- The README's Rust snippets are compiled as doc tests (`ReadmeDoctests` in `src/lib.rs`, with the `encode` feature). Fragments that need a terminal or a file next to the code are marked `rust,ignore`; keep any new snippet compilable instead when it can be, and use `text` for fences that are not Rust. The ratatui example in `src/ratatui.rs` runs on `TestBackend`.
- Test files for scratch work belong in the session scratchpad directory, not in the repository.

## Conventions

- The project is dual licensed MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`; `license` in both `Cargo.toml` files). Source files carry no license headers. Only add dependencies whose licenses are compatible with that (MIT, Apache-2.0, BSD, ISC, Unicode; not GPL or LGPL).
- Tabs for indentation in every file, including Markdown code blocks (YAML is the exception, since it forbids tabs). No emojis.
- `.editorconfig` is the source of truth for formatting, and `rustfmt.toml` mirrors it; keep the two in step.
- CI (`.github/workflows/ci.yml`) runs fmt, clippy with warnings denied, the tests with all and no features, each feature alone, and a 1.89 build (pull requests only), and `cargo semver-checks` against the last crates.io release (skipped until the first release exists). It runs on pushes to `master` and on pull requests, and cancels superseded runs. Run the same commands before committing.
- Commit at the end of each milestone, with a message explaining what changed and why. Do not leave finished work uncommitted.
- Report test failures and skipped steps plainly. When a test fails, check whether the test or the code is wrong before changing either.
- Prefer measuring to assuming for size and speed claims; the README compression table came from real encodes.

## Versioning

This is a public library and command line tool, so changes to what users can see need more care than they would in a private crate. Release 0.1.1 is published on crates.io and tagged `v0.1.1`; the manifests say the version of the last release until the next release commit changes them. There are two separate version numbers: the crate version (semver) and the `.cvid` format version byte.

- **What counts as public.** Everything `pub` in the library, the CLI's options, defaults and exit codes, the cargo feature names, and the file format. A change to any of them is a breaking change unless it only adds something.
- **Option structs.** `EncodeOptions`, `PlaybackOptions`, `PlayOptions`, `WriteOptions`, `VideoOptions`, `Header`, `Clip` and `ClipFrame` are `#[non_exhaustive]`, so adding a field is not breaking. Outside the crate they cannot be built with a struct literal (not even with `..Default::default()`); use `Default` plus the setters (made by the `setters!` macro in `lib.rs`), `Clip::new` and `ClipFrame::new`, or assign the public fields. A new field needs a setter and a default that keeps the old behavior.
- **Enums.** `Error`, `Mode`, `Compression`, `Paint`, `ColorDepth`, `Dither`, `LoadError` and `FrameKind` are `#[non_exhaustive]` (so is the struct `Styled`), so adding a variant or field is not breaking for the crate. Give a new public enum or plain-data struct the same attribute unless the format fixes its shape (`Rgb`, `Cell`). A new `Mode` is a format change, though: older readers reject the file with `UnknownMode`.
- **The file format.** Readers must keep reading every file an earlier release wrote. Extend the format with a new header flag (see "Changing the format"); bump the version byte only for a change old readers could not safely ignore, and keep a reader for the old version.
- **Dependencies in the public API.** `VideoWidget` implements a `ratatui-core` trait. Keep the `ratatui` feature on `ratatui-core` 0.1; when a newer major appears, add a new feature (a renamed dependency, for example `ratatui-core-0_2`) that implements the new trait for the same widget, so using a newer ratatui is not a breaking change. Dropping an old version is breaking (a minor release before 1.0, a major one after). No other dependency's types may appear in the public API (see "`image` stays internal"). Raising `rust-version` (1.89, written down in the README under "Versioning") is also treated as breaking before 1.0 and as a minor release after.
- **Both crates move together.** `clivid-macros` depends on `clivid` by version. Release them in the same step with matching numbers.
- **Releases are deliberate.** Do not change a version number in a feature commit. Cut a release in its own commit, tag it `vX.Y.Z`, and keep `CHANGELOG.md` up to date: breaking changes first, new entries under "Unreleased" in the commit that makes them, renamed to the version in the release commit. Before 1.0, a breaking change bumps the minor number (0.1 to 0.2); do not hide one in a patch release.
- **Release steps.** Tags are made on `master`; there is no separate release branch.
	1. CI is green on `master`. Run `cargo semver-checks` locally. The `semver` job is expected to be red while breaking changes wait under "Unreleased", because the manifests still name the last release; it goes green once the release commit bumps the version, so do not work around it by changing a version in a feature commit.
	2. In one release commit: rename "Unreleased" in `CHANGELOG.md` to the version and date, and set the version in both manifests (and the `clivid` dependency version in `clivid-macros/Cargo.toml`). Update the README if it names a version.
	3. `cargo publish --dry-run` for `clivid`. The `clivid-macros` dry run only passes once the matching `clivid` is on crates.io.
	4. Push `master`, wait for CI, then `git tag vX.Y.Z` and `git push origin vX.Y.Z`. `.github/workflows/release.yml` checks the tag against both manifests and the changelog, runs the tests, publishes `clivid` then `clivid-macros` through crates.io Trusted Publishing (no stored token), and creates the GitHub Release from the changelog section. It skips a crate that is already published, so a failed run can be re-run.
	5. Publishing by hand (`cargo publish`, then `cargo publish -p clivid-macros`) is only a fallback, for example if Trusted Publishing is broken. The Trusted Publisher settings on crates.io name the repository and `release.yml`; renaming that file means updating them for both crates.
	6. A published version cannot be deleted or reused, only yanked, so a mistake means a new patch release.
- **Checking.** Once there is a first release, `cargo semver-checks` runs in CI against the last published version; run it locally before each release too.

### Criteria for 1.0.0

1.0 promises that nothing breaks until 2.0, so wait until all of these hold:

1. A 0.x release is on crates.io and the ratatui project has shipped the easter egg with it, so the API has met a real consumer.
2. The format is frozen: golden `.cvid` files (each mode, plain, LZ4 and zstd) are committed under `tests/` and must keep parsing to known cells, and the format description in `src/format/mod.rs` and the README is complete.
3. The public API has been reviewed: the option structs are settled (`#[non_exhaustive]` with setters), nothing is `pub` by accident (`#![warn(missing_docs)]` is on), and the `ratatui-core` coupling is handled by the additive-feature policy above. The 0.2.0 release was that review: it hid `image` behind `RgbaFrame`, made growable enums non_exhaustive, moved spans of time to `Duration` and made `resize` fallible. Streaming encode was added as a new type (`encode::Encoder`), so `encode::encode` keeps its signature. Redo the review of what changed since 0.2.0 before tagging 1.0.
4. At least one release has gone by with no breaking change, and none is known to be pending.
5. `cargo semver-checks` runs in CI, `CHANGELOG.md` exists, and the minimum Rust version policy is written down.

## Known gaps

Not built, in rough order of usefulness: a GIF/APNG writer for converting back, and Kitty/Sixel output. Streaming encode exists for video (`Encoder`, `stream_video`) but not for GIF input, whose frames are all decoded up front. The mono fallback assumes light text on a dark background.
