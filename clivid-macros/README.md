# clivid-macros

Compile-time video embedding for [clivid](https://crates.io/crates/clivid). `include_video!` converts an image, animated GIF or video into clivid's `.cvid` format while your crate compiles, so the source file never has to be shipped or converted by hand.

```toml
[dependencies]
clivid = "0.1"
clivid-macros = "0.1"
```

```rust,ignore
static EGG: &[u8] = clivid_macros::include_video!("assets/egg.mp4", mode = "octant", cols = 40, rows = 12, fps = 12);

let video = clivid::Video::parse(EGG)?;
```

Video input needs `ffmpeg` on the build machine. The settings are listed in the [crate documentation](https://docs.rs/clivid-macros), and the rest of the library in the [clivid README](https://github.com/komputerwiz/clivid#readme).

Licensed under either of Apache License, Version 2.0 or MIT license, at your option.
