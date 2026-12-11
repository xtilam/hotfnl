use notify::{Event, RecursiveMode, Watcher};
use smol::channel::unbounded;
use std::{collections::BTreeMap, path::PathBuf};

/// Watches a set of filesystem paths and fans out change events to multiple channels.
pub struct FileWatcher {
  pub files: BTreeMap<PathBuf, bool>,
  watcher: Option<notify::RecommendedWatcher>,
  list_tx: Vec<smol::channel::Sender<notify::Event>>,
}

type Channel = (
  smol::channel::Sender<notify::Event>,
  smol::channel::Receiver<notify::Event>,
);

impl FileWatcher {
  pub fn new() -> Self {
    Self {
      files: BTreeMap::new(),
      watcher: None,
      list_tx: vec![],
    }
  }

  /// Returns whether the watcher has been started.
  pub fn is_running(&self) -> bool {
    self.watcher.is_some()
  }

  /// Registers and returns a new event channel that will receive watch events.
  pub fn new_channel(&mut self) -> Channel {
    let (tx, rx) = unbounded::<notify::Event>();
    self.list_tx.push(tx.clone());
    (tx, rx)
  }

  /// Starts the watcher for all registered paths. Returns `None` if it is already
  /// running or could not be started.
  pub fn run(&mut self) -> Option<()> {
    (!self.is_running()).then_some(())?;
    self.watcher = notify::recommended_watcher({
      let list_tx = self.list_tx.clone();
      move |res: notify::Result<Event>| match res {
        Ok(event) => list_tx.iter().for_each(|sender| {
          // Unbounded channel: never blocks the notify thread.
          sender.try_send(event.clone()).ok();
        }),
        Err(e) => eprintln!("watch error: {:?}", e),
      }
    })
    .ok();
    let watcher = self.watcher.as_mut()?;
    self.files.iter().for_each(|(path, recursive)| {
      watcher
        .watch(
          path,
          recursive
            .then_some(RecursiveMode::Recursive)
            .unwrap_or(RecursiveMode::NonRecursive),
        )
        .ok();
    });

    Some(())
  }
}
