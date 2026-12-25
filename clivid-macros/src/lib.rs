//! Compile-time video embedding for [clivid](https://docs.rs/clivid).
//!
//! [`include_video!`] converts an image, animated GIF or video into clivid's `.cvid` format
//! while your crate compiles and expands to the bytes, so the source file never has to be
//! shipped or converted by hand.

use clivid::encode::{
	self, Dither, EncodeOptions,
	source::{self, VideoOptions},
};
use clivid::{Compression, Mode};
use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Encode an image, animated GIF or video into `.cvid` data at compile time.
///
/// Expands to a `&'static [u8; N]`, ready for `clivid::Video::parse`:
///
/// ```ignore
/// static EGG: &[u8] = clivid_macros::include_video!(
///     "assets/egg.mp4",
///     mode = "octant",
///     cols = 40,
///     rows = 12,
///     fps = 12,
///     colors = 64,
///     compression = "zstd",
///     loops = 1,
/// );
///
/// let video = clivid::Video::parse(EGG)?;
/// ```
///
/// The first argument is the path to the source file. Relative paths are resolved from the
/// directory of your crate's `Cargo.toml`. The file is tracked, so changing it rebuilds the
/// crate. Everything after it is an optional `name = value` setting, matching the options of
/// `clivid encode`:
///
/// | setting | value | default |
/// |---|---|---|
/// | `mode` | `"half"`, `"quadrant"`, `"sextant"`, `"octant"`, `"braille"` or `"ascii"` | `"half"` |
/// | `cols`, `rows` | maximum size in terminal cells | `80`, `24` |
/// | `colors` | palette size, 2 to 256 | `256` |
/// | `compression` | `"none"`, `"lz4"` or `"zstd"`; needs clivid's `lz4` or `zstd` feature at runtime, and this crate's `zstd` feature to write zstd | `"none"` |
/// | `zstd_level` | zstd level, 1 to 22 | `19` |
/// | `lz4` | same as `compression = "lz4"` when `true` | `false` |
/// | `loops` | times to play, 0 for forever | `0` |
/// | `keyframe_interval` | frames between full key frames | `60` |
/// | `fps`, `start`, `duration` | video only: sampling rate, and the seconds to skip and to keep | `10` |
/// | `dither`, `threshold`, `invert` | braille/ascii options, as in the CLI | |
///
/// Video files (anything but PNG, JPEG and GIF) are decoded with `ffmpeg`, which must be on
/// `PATH` while compiling. Encoding runs in the compiler, so an optimized build of this crate
/// makes video input much faster:
///
/// ```toml
/// [profile.dev.build-override]
/// opt-level = 3
/// ```
#[proc_macro]
pub fn include_video(input: TokenStream) -> TokenStream {
	match expand(input) {
		Ok(tokens) => tokens,
		Err((span, message)) => compile_error(span, &message),
	}
}

fn expand(input: TokenStream) -> Result<TokenStream, (Span, String)> {
	let (path, path_span, settings) = parse_args(input)?;

	let manifest_dir = match std::env::var_os("CARGO_MANIFEST_DIR") {
		Some(dir) => PathBuf::from(dir),
		None => return Err((path_span, "CARGO_MANIFEST_DIR is not set; use an absolute path".into())),
	};
	let plain: Vec<(String, Value)> = settings.iter().map(|(k, v, ..)| (k.clone(), v.clone())).collect();
	let (bytes, full_path) = build(&path, &plain, &manifest_dir).map_err(|e| {
		let span = match e.setting {
			Some(i) if e.at_name => settings[i].2,
			Some(i) => settings[i].3,
			None => path_span,
		};
		(span, e.message)
	})?;

	// `include_bytes!` makes rustc (and so cargo) track the source file. It is an unused
	// constant, so the bytes are not linked into the program.
	let mut body: TokenStream =
		format!("const _: &[u8] = include_bytes!({:?});", full_path.display().to_string()).parse().expect("valid tokens");
	body.extend([TokenTree::Literal(Literal::byte_string(&bytes))]);
	Ok(TokenStream::from(TokenTree::Group(Group::new(Delimiter::Brace, body))))
}

// ---------------------------------------------------------------------------------------
// Building: independent of the proc_macro API so it can be unit tested.
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Value {
	Str(String),
	Num(f64),
	Bool(bool),
}

#[derive(Debug)]
struct BuildError {
	message: String,
	/// Index of the setting at fault, or `None` for the path.
	setting: Option<usize>,
	/// Whether the setting's name is at fault, rather than its value.
	at_name: bool,
}

const KEYS: &[&str] = &[
	"mode",
	"cols",
	"rows",
	"colors",
	"compression",
	"zstd_level",
	"lz4",
	"loops",
	"keyframe_interval",
	"fps",
	"start",
	"duration",
	"dither",
	"threshold",
	"invert",
];

fn build(path: &str, settings: &[(String, Value)], manifest_dir: &Path) -> Result<(Vec<u8>, PathBuf), BuildError> {
	let (opts, video_opts) = apply_settings(settings)?;

	let full = Path::new(path);
	let full = if full.is_absolute() { full.to_path_buf() } else { manifest_dir.join(full) };
	let fail = |what: &str, e: &dyn std::fmt::Display| BuildError {
		message: format!("{what} {}: {e}", full.display()),
		setting: None,
		at_name: false,
	};
	let frames = source::load_auto(&full, &opts, &video_opts).map_err(|e| fail("cannot read", &e))?;
	let bytes = encode::encode(&frames, &opts).map_err(|e| fail("cannot encode", &e))?;
	Ok((bytes, full))
}

fn apply_settings(settings: &[(String, Value)]) -> Result<(EncodeOptions, VideoOptions), BuildError> {
	let mut opts = EncodeOptions::default();
	let mut video = VideoOptions::default();

	for (i, (key, value)) in settings.iter().enumerate() {
		if settings[..i].iter().any(|(earlier, _)| earlier == key) {
			return Err(BuildError { message: format!("`{key}` is set more than once"), setting: Some(i), at_name: true });
		}
		let err = |message: String| BuildError { message, setting: Some(i), at_name: false };
		let expected = |what: &str| err(format!("`{key}` expects {what}"));

		let string = || match value {
			Value::Str(s) => Ok(s.as_str()),
			_ => Err(expected("a string")),
		};
		let boolean = || match value {
			Value::Bool(b) => Ok(*b),
			_ => Err(expected("true or false")),
		};
		let number = || match value {
			Value::Num(n) => Ok(*n),
			_ => Err(expected("a number")),
		};
		let integer = |max: u64| match value {
			Value::Num(n) if n.fract() == 0.0 && *n >= 0.0 && *n <= max as f64 => Ok(*n as u64),
			_ => Err(expected(&format!("a whole number from 0 to {max}"))),
		};
		let seconds = || match number()? {
			n if n >= 0.0 => Duration::try_from_secs_f64(n).map_err(|_| expected("a non-negative number of seconds")),
			_ => Err(expected("a non-negative number of seconds")),
		};

		match key.as_str() {
			"mode" => opts.mode = string()?.parse::<Mode>().map_err(err)?,
			"dither" => opts.dither = string()?.parse::<Dither>().map_err(err)?,
			"cols" => opts.max_cols = integer(u16::MAX as u64)? as u16,
			"rows" => opts.max_rows = integer(u16::MAX as u64)? as u16,
			"colors" => opts.colors = integer(256)? as u16,
			"loops" => opts.loops = integer(u16::MAX as u64)? as u16,
			"keyframe_interval" => opts.keyframe_interval = integer(u32::MAX as u64)? as u32,
			"threshold" => opts.threshold = integer(255)? as u8,
			"invert" => opts.invert = boolean()?,
			"compression" => {
				let name = string()?;
				opts.compression = Compression::from_name(name)
					.ok_or_else(|| err(format!("unknown compression '{name}' (expected none, lz4 or zstd)")))?;
				if opts.compression == Compression::Zstd && !cfg!(feature = "zstd") {
					return Err(err("`compression = \"zstd\"` needs clivid-macros's `zstd` feature".to_string()));
				}
			}
			"zstd_level" => opts.zstd_level = integer(22)?.max(1) as i32,
			"lz4" => {
				if settings.iter().any(|(k, _)| k == "compression") {
					return Err(err("`lz4` and `compression` cannot both be set".to_string()));
				}
				opts.compression = if boolean()? { Compression::Lz4 } else { Compression::None };
			}
			"fps" => match number()? {
				n if n > 0.0 && n.is_finite() => video.fps = n,
				_ => return Err(expected("a positive number")),
			},
			"start" => video.start = Some(seconds()?),
			"duration" => video.duration = Some(seconds()?),
			_ => {
				return Err(BuildError {
					message: format!("unknown setting `{key}` (expected one of: {})", KEYS.join(", ")),
					setting: Some(i),
					at_name: true,
				});
			}
		}
	}
	Ok((opts, video))
}

// ---------------------------------------------------------------------------------------
// Token parsing and error reporting.
// ---------------------------------------------------------------------------------------

/// A setting's name, value, and the spans of each.
type Setting = (String, Value, Span, Span);

fn parse_args(input: TokenStream) -> Result<(String, Span, Vec<Setting>), (Span, String)> {
	let mut tokens = input.into_iter().peekable();

	let Some(first) = tokens.next() else {
		return Err((Span::call_site(), "expected the path of a file, e.g. include_video!(\"assets/clip.mp4\")".into()));
	};
	let path_span = first.span();
	let path = match literal_value(&first) {
		Some(Value::Str(s)) => s,
		_ => return Err((path_span, "the first argument must be a string literal path".into())),
	};

	let mut settings = Vec::new();
	while let Some(token) = tokens.next() {
		match &token {
			TokenTree::Punct(p) if p.as_char() == ',' => {}
			other => return Err((other.span(), "expected `,` between arguments".into())),
		}
		let Some(key_token) = tokens.next() else { break }; // trailing comma
		let TokenTree::Ident(key) = &key_token else {
			return Err((key_token.span(), "expected a setting name such as `mode`".into()));
		};
		let key_name = key.to_string();
		match tokens.next() {
			Some(TokenTree::Punct(p)) if p.as_char() == '=' => {}
			Some(other) => return Err((other.span(), format!("expected `=` after `{key_name}`"))),
			None => return Err((key.span(), format!("expected `= value` after `{key_name}`"))),
		}
		let Some(mut value_token) = tokens.next() else {
			return Err((key.span(), format!("`{key_name}` needs a value")));
		};

		let mut negative = false;
		if matches!(&value_token, TokenTree::Punct(p) if p.as_char() == '-') {
			negative = true;
			value_token = tokens.next().ok_or((key.span(), format!("`{key_name}` needs a value")))?;
		}
		let value = match (literal_value(&value_token), negative) {
			(Some(Value::Num(n)), true) => Value::Num(-n),
			(Some(v), false) => v,
			_ => return Err((value_token.span(), "expected a string, number, true or false".into())),
		};
		settings.push((key_name, value, key.span(), value_token.span()));
	}
	Ok((path, path_span, settings))
}

/// Interpret a token as a string, number or boolean literal.
fn literal_value(token: &TokenTree) -> Option<Value> {
	match token {
		TokenTree::Ident(id) => match id.to_string().as_str() {
			"true" => Some(Value::Bool(true)),
			"false" => Some(Value::Bool(false)),
			_ => None,
		},
		TokenTree::Literal(lit) => {
			let text = lit.to_string();
			if let Some(body) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
				return unescape(body).map(Value::Str);
			}
			let mut digits = text.replace('_', "");
			for suffix in ["u8", "u16", "u32", "u64", "usize", "i32", "i64", "f32", "f64"] {
				if let Some(stripped) = digits.strip_suffix(suffix) {
					digits = stripped.to_string();
					break;
				}
			}
			digits.parse::<f64>().ok().map(Value::Num)
		}
		_ => None,
	}
}

/// Resolve the escapes a path or setting string might plausibly use.
fn unescape(body: &str) -> Option<String> {
	let mut out = String::new();
	let mut chars = body.chars();
	while let Some(c) = chars.next() {
		if c != '\\' {
			out.push(c);
			continue;
		}
		out.push(match chars.next()? {
			'\\' => '\\',
			'"' => '"',
			'\'' => '\'',
			'n' => '\n',
			't' => '\t',
			'0' => '\0',
			_ => return None,
		});
	}
	Some(out)
}

/// `::core::compile_error!{ "message" }`, with every token pointing at `span`.
fn compile_error(span: Span, message: &str) -> TokenStream {
	let mut group = Group::new(Delimiter::Brace, TokenStream::from(TokenTree::Literal(Literal::string(message))));
	group.set_span(span);

	let mut tokens = vec![
		TokenTree::Punct(Punct::new(':', Spacing::Joint)),
		TokenTree::Punct(Punct::new(':', Spacing::Alone)),
		TokenTree::Ident(Ident::new("core", span)),
		TokenTree::Punct(Punct::new(':', Spacing::Joint)),
		TokenTree::Punct(Punct::new(':', Spacing::Alone)),
		TokenTree::Ident(Ident::new("compile_error", span)),
		TokenTree::Punct(Punct::new('!', Spacing::Alone)),
		TokenTree::Group(group),
	];
	for token in &mut tokens {
		token.set_span(span);
	}
	tokens.into_iter().collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn s(key: &str, value: Value) -> (String, Value) {
		(key.to_string(), value)
	}
	fn text(v: &str) -> Value {
		Value::Str(v.to_string())
	}
	fn fixtures() -> PathBuf {
		Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
	}
	fn message(r: Result<(Vec<u8>, PathBuf), BuildError>) -> String {
		r.unwrap_err().message
	}

	#[test]
	fn a_repeated_setting_is_an_error_at_the_second_name() {
		let err = apply_settings(&[s("cols", Value::Num(40.0)), s("rows", Value::Num(10.0)), s("cols", Value::Num(50.0))]).unwrap_err();
		assert_eq!(err.message, "`cols` is set more than once");
		assert_eq!((err.setting, err.at_name), (Some(2), true));
	}

	#[test]
	fn settings_map_onto_options() {
		let (opts, video) = apply_settings(&[
			s("mode", text("octant")),
			s("cols", Value::Num(40.0)),
			s("rows", Value::Num(12.0)),
			s("colors", Value::Num(64.0)),
			s("compression", text("lz4")),
			s("zstd_level", Value::Num(9.0)),
			s("loops", Value::Num(2.0)),
			s("dither", text("atkinson")),
			s("threshold", Value::Num(100.0)),
			s("invert", Value::Bool(true)),
			s("fps", Value::Num(12.5)),
			s("start", Value::Num(1.0)),
			s("duration", Value::Num(3.0)),
		])
		.unwrap();
		assert_eq!(opts.mode, Mode::Octant);
		assert_eq!((opts.max_cols, opts.max_rows, opts.colors, opts.loops), (40, 12, 64, 2));
		assert_eq!((opts.compression, opts.zstd_level), (Compression::Lz4, 9));
		assert!(opts.invert);
		assert_eq!((opts.dither, opts.threshold), (Dither::Atkinson, 100));
		assert_eq!((video.fps, video.start, video.duration), (12.5, Some(Duration::from_secs(1)), Some(Duration::from_secs(3))));
	}

	#[test]
	fn bad_settings_name_the_culprit() {
		let cases = [
			(s("moed", text("half")), "unknown setting `moed`"),
			(s("mode", text("hexagon")), "unknown mode 'hexagon'"),
			(s("mode", Value::Num(1.0)), "`mode` expects a string"),
			(s("cols", text("wide")), "`cols` expects a whole number"),
			(s("cols", Value::Num(1.5)), "`cols` expects a whole number"),
			(s("cols", Value::Num(70000.0)), "from 0 to 65535"),
			(s("colors", Value::Num(300.0)), "from 0 to 256"),
			(s("lz4", text("yes")), "`lz4` expects true or false"),
			(s("compression", text("gzip")), "unknown compression 'gzip'"),
			(s("compression", Value::Bool(true)), "`compression` expects a string"),
			(s("zstd_level", Value::Num(23.0)), "from 0 to 22"),
			(s("fps", Value::Num(0.0)), "`fps` expects a positive number"),
			(s("start", Value::Num(-1.0)), "non-negative"),
			(s("start", Value::Num(1e30)), "non-negative"),
			(s("dither", text("blurry")), "unknown dither"),
		];
		for (setting, expected) in cases {
			// An earlier valid setting means the reported index is not simply zero.
			let settings = [s("rows", Value::Num(10.0)), setting];
			let err = apply_settings(&settings).unwrap_err();
			assert!(err.message.contains(expected), "{}: wanted {expected:?}", err.message);
			assert_eq!(err.setting, Some(1));
		}
		let unknown = apply_settings(&[s("bogus", Value::Bool(true))]).unwrap_err();
		assert!(unknown.message.contains("expected one of: mode, cols"), "{}", unknown.message);
	}

	#[test]
	fn builds_a_video_from_a_fixture() {
		let settings = [s("mode", text("quadrant")), s("cols", Value::Num(16.0)), s("rows", Value::Num(4.0))];
		let (bytes, path) = build("pattern.png", &settings, &fixtures()).unwrap();
		assert_eq!(path, fixtures().join("pattern.png"));
		let video = clivid::Video::parse(&bytes).unwrap();
		assert_eq!(video.header().mode, Mode::Quadrant);
		assert!(video.header().cols <= 16 && video.header().rows <= 4);
	}

	#[test]
	fn absolute_paths_are_used_as_given() {
		let absolute = fixtures().join("pattern.png");
		let (_, path) = build(absolute.to_str().unwrap(), &[], Path::new("/does/not/matter")).unwrap();
		assert_eq!(path, absolute);
	}

	#[test]
	fn errors_mention_the_file() {
		let missing = message(build("nope.png", &[], &fixtures()));
		assert!(missing.starts_with("cannot read ") && missing.contains("nope.png"), "{missing}");

		let junk = message(build("junk.bin", &[], &fixtures()));
		assert!(junk.contains("junk.bin"), "{junk}");
	}

	#[test]
	fn string_escapes() {
		assert_eq!(unescape(r#"a\\b\"c"#).as_deref(), Some("a\\b\"c"));
		assert_eq!(unescape(r"bad\q"), None);
	}
}
