//! Plays a `.cvid` embedded in the binary inside a ratatui frame, the way an
//! easter egg would. Press q or Esc to quit.
//!
//!     cargo run --example ratatui_egg --features ratatui
//!
//! `assets/egg.cvid` was made from a generated test pattern with:
//!
//!     ffmpeg -f lavfi -i "gradients=s=240x120:d=3:speed=0.04:rate=12:type=spiral:nb_colors=4:seed=7" \
//!         -pix_fmt yuv420p egg.mp4
//!     clivid encode egg.mp4 -o examples/assets/egg.cvid --cols 40 --rows 12 --fps 12 --colors 64 --loops 3

use clivid::{Playback, Video, ratatui::VideoWidget};
use ratatui::{
	DefaultTerminal,
	crossterm::event::{self, Event, KeyCode, KeyEventKind},
	layout::{Constraint, Layout},
	widgets::{Block, Paragraph},
};
use std::time::{Duration, Instant};

/// The animation is compiled into the executable.
static EGG: &[u8] = include_bytes!("assets/egg.cvid");

fn main() -> Result<(), Box<dyn std::error::Error>> {
	let video = Video::parse(EGG)?;
	let widget = VideoWidget::new(&video);
	let mut playback = Playback::new(&video)?;

	let mut terminal = ratatui::init();
	let result = run(&mut terminal, &video, &widget, &mut playback);
	ratatui::restore();
	result
}

fn run(
	terminal: &mut DefaultTerminal,
	video: &Video<'_>,
	widget: &VideoWidget,
	playback: &mut Playback,
) -> Result<(), Box<dyn std::error::Error>> {
	let mut last_tick = Instant::now();
	loop {
		let now = Instant::now();
		playback.tick(video, now - last_tick)?;
		last_tick = now;

		terminal.draw(|frame| {
			let block = Block::bordered().title(" clivid ");
			let inner = block.inner(frame.area());
			frame.render_widget(block, frame.area());

			let [picture, status] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
			frame.render_stateful_widget(widget, picture, playback);

			let text = format!(
				"frame {}/{}{}   q to quit",
				playback.frame_index() + 1,
				video.header().frame_count,
				if playback.is_finished() { "   (finished)" } else { "" },
			);
			frame.render_widget(Paragraph::new(text).centered(), status);
		})?;

		if event::poll(Duration::from_millis(16))? {
			match event::read()? {
				Event::Key(key) if key.kind == KeyEventKind::Press && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) => {
					return Ok(());
				}
				_ => {}
			}
		}
	}
}
