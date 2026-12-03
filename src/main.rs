use clap::{Parser, Subcommand};
use clivid::{FrameKind, Video, encode::EncodeOptions, player::term::PlayOptions};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about = "Encode and play back video in the terminal")]
struct Cli {
	#[command(subcommand)]
	command: Command,
}

#[derive(Subcommand)]
enum Command {
	/// Convert an image or animated GIF into a .cvid file
	Encode {
		input: PathBuf,
		#[arg(short, long)]
		output: PathBuf,
		/// Maximum width in terminal columns
		#[arg(long, default_value_t = 80)]
		cols: u16,
		/// Maximum height in terminal rows
		#[arg(long, default_value_t = 24)]
		rows: u16,
		/// Palette size (2-256)
		#[arg(long, default_value_t = 256)]
		colors: u16,
		/// Frames between forced key frames
		#[arg(long, default_value_t = 60)]
		keyframe_interval: u32,
	},
	/// Play a .cvid file full-screen (q, Esc or Ctrl-C to quit)
	Play {
		input: PathBuf,
		/// Number of times to play (0 = forever); defaults to the file's setting
		#[arg(long)]
		loops: Option<u16>,
	},
	/// Print information about a .cvid file
	Info { input: PathBuf },
}

fn main() -> ExitCode {
	match run(Cli::parse()) {
		Ok(()) => ExitCode::SUCCESS,
		Err(e) => {
			eprintln!("error: {e}");
			ExitCode::FAILURE
		}
	}
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
	match cli.command {
		Command::Encode { input, output, cols, rows, colors, keyframe_interval } => {
			let frames = clivid::encode::source::load(&input)?;
			let opts = EncodeOptions {
				max_cols: cols,
				max_rows: rows,
				colors,
				keyframe_interval,
				..Default::default()
			};
			let bytes = clivid::encode::encode(&frames, &opts)?;
			std::fs::write(&output, &bytes)?;
			eprintln!("wrote {} ({} bytes)", output.display(), bytes.len());
		}
		Command::Play { input, loops } => {
			let bytes = std::fs::read(&input)?;
			let video = Video::parse(&bytes)?;
			clivid::player::term::play(&video, &PlayOptions { loops })?;
		}
		Command::Info { input } => {
			let bytes = std::fs::read(&input)?;
			let video = Video::parse(&bytes)?;
			let h = video.header();
			let (mut keys, mut deltas, mut duration_ms) = (0u32, 0u32, 0u64);
			for frame in video.frames() {
				let frame = frame?;
				match frame.kind {
					FrameKind::Key => keys += 1,
					FrameKind::Delta => deltas += 1,
				}
				duration_ms += frame.delay_ms as u64;
			}
			println!("mode:      {:?}", h.mode);
			println!("size:      {}x{} cells", h.cols, h.rows);
			println!("palette:   {} colours", video.palette_len());
			println!("frames:    {} ({keys} key, {deltas} delta)", h.frame_count);
			println!("duration:  {:.2}s", duration_ms as f64 / 1000.0);
			println!("loops:     {}", if h.loop_count == 0 { "forever".to_string() } else { h.loop_count.to_string() });
			println!("file size: {} bytes", bytes.len());
		}
	}
	Ok(())
}
