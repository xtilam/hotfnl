use anyhow::Result;
use crossterm::event::KeyEvent;
use ratatui::{Frame, Terminal, backend::CrosstermBackend};
use std::sync::mpsc;

pub enum TuiAppAction {
  ReRender,
  Quit,
}

/// Every wake-up source of the render loop.
pub enum AppEvent {
  Action(TuiAppAction),
  Key(KeyEvent),
}

/// Sending half handed to components. Wraps a raw [`mpsc::Sender`] so callers keep the
/// `tx.send(action)` API while the channel only carries [`AppEvent`].
#[derive(Clone)]
pub struct AppTx(mpsc::Sender<AppEvent>);

impl AppTx {
  pub fn send(&self, action: TuiAppAction) -> Result<(), mpsc::SendError<AppEvent>> {
    self.0.send(AppEvent::Action(action))
  }
}

pub struct Tui {
  pub tui: Terminal<CrosstermBackend<std::io::Stdout>>,
}
impl Tui {
  pub fn new() -> Result<Self> {
    let backend = CrosstermBackend::new(std::io::stdout());
    let tui = Terminal::new(backend)?;
    Ok(Self { tui })
  }
  pub fn run_tui(&mut self, mut app: impl RComponent) -> Result<()> {
    use TuiAppAction::*;
    let (tx, rx) = mpsc::channel::<AppEvent>();

    // hotfnl::use_local_event!(|e| e.on_patch_success({
    //   let tx = tx.clone();
    //   move || {
    //     tx.send(ReRender).ok();
    //   }
    // }));
    let tx_term = tx.clone();
    std::thread::spawn(move || -> Result<()> {
      loop {
        if let Ok(crossterm::event::Event::Key(key)) = crossterm::event::read() {
          tx_term.send(AppEvent::Key(key))?;
        }
      }
    });
    let tx = AppTx(tx);
    tx.send(ReRender).ok();
    while let Ok(event) = rx.recv() {
      match event {
        AppEvent::Action(Quit) => break,
        AppEvent::Action(ReRender) => {
          self.tui.draw(|frame| {
            app.render(frame);
          })?;
        }
        AppEvent::Key(key) => {
          app.key_handler(&key, &tx);
        }
      }
    }
    Ok(())
  }
}

pub trait RComponent {
  fn key_handler(&mut self, key: &KeyEvent, tx: &AppTx) {
    let _ = key;
    let _ = tx;
  }
  fn render(&self, frame: &mut Frame);
}
