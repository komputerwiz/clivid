# TODO

Work to finish before releasing 1.0.0, in rough order. The reasoning behind the criteria is in the "Versioning" section of `CLAUDE.md`. Tick an item off in the commit that completes it.

## 1. Get a 0.x release out

Nothing has been published or tagged yet, and the API has not met a real consumer.

- [ ] Check the crates.io metadata and the package contents (`cargo package --list` for both crates), then publish `clivid` and `clivid-macros` 0.1.0 together and tag `v0.1.0`.
- [x] Add `CHANGELOG.md`, listing breaking changes first. Start it with the 0.1.0 release.
- [x] Add `[package.metadata.docs.rs]` with `all-features = true`, and check that the docs build.
- [ ] Have the ratatui project depend on the release and ship the easter egg with it. Write down anything awkward it turns up here.

## 2. Freeze the file format

- [x] Commit golden `.cvid` files under `tests/`: one per mode, with and without LZ4 (planar and interleaved), including key frames, deltas, a skip longer than 65535 cells and a delay of 0. Tests must keep parsing them to known cells.
- [x] Make sure the format description in `src/format/mod.rs` and the README is complete and agrees with the reader. Decide how the version byte and the header flags will be used from here on.
- [x] Decide whether any further render mode is planned. A new `Mode` makes older readers fail with `UnknownMode`, so add it before 1.0 if it is going to happen. (Decided: none planned; all six modes, sextant and octant included, are in the format.)

## 3. Review the public API

- [x] Option structs (`EncodeOptions`, `PlaybackOptions`, `PlayOptions`, `WriteOptions`, `Header`): choose `#[non_exhaustive]` with builders, or keep struct literals and promise to add fields only with defaults. Update the README examples to match.
- [x] Go through `cargo doc --all-features` and remove anything `pub` by accident. Check that every public item has a doc comment.
- [x] Decide whether `Clip` and `ClipFrame` should keep public fields. Callers can currently make a `Clip` whose cell count does not match its size, which only `to_bytes` catches.
- [x] `Playback::restart` and `restart_with` take a `&Video` that they do not use. Drop it now, or keep it on purpose and say why.
- [x] `encode::resize` takes a `Clip` but lives in `encode` because it needs the `image` crate. Decide whether that is the final home.
- [x] Accept or remove the `ratatui-core` coupling. `VideoWidget` exposes its types, so a major version bump there is a breaking change for us.
- [x] Streaming encode for long videos. `encode::encode` takes `&[(RgbaImage, u16)]`, so streaming would change its signature. Build it first, or commit to adding it as a new function and keeping this one. (Done: `encode::Encoder`, with `encode::encode` unchanged.)
- [x] Write the minimum-Rust-version policy down, in `CLAUDE.md` and the README.

## 4. Tests and CI

- [x] Add `cargo semver-checks` to CI, running against the last published version.
- [x] Run the 1.89 build locally once. CI only does it on pull requests, and so far it has not been run for the editing and playback changes.
- [x] Test the terminal player's keys and `--inline` automatically. Today they are only checked by driving a pty by hand. A test that runs `clivid play` under `script` (as in `CLAUDE.md`) and checks the timing and escape sequences would cover it.
- [x] Compile the README snippets as doc tests, or mark clearly the ones that cannot be. The ratatui example in `src/ratatui.rs` is `ignore`.

## 5. After a quiet release

- [ ] Go at least one release with no breaking change and none known to be pending, then release 1.0.0.

## Not blockers

Ideas that can wait, or arrive after 1.0 as additions:

- Seek to a frame number, or to a marker, instead of only a time.
- An on-screen status line in the player (paused, speed, position).
- Boomerang and reverse playback, which needs the frames decoded up front.
- A GIF or APNG writer, for converting back.
- Kitty and Sixel output.
- A mono fallback for dark-on-light terminals.
