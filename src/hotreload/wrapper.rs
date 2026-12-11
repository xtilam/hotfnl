//! The wrapper binary's orchestration logic.
//!
//! The generated wrapper binary drives the hot-reload loop: it runs the app, watches
//! source files, triggers rebuilds, and snapshots updated libraries.
//!
//! Everything runs asynchronously on a local smol executor bound to the wrapper's main
//! thread. In particular the async-process driver is a task on that executor, so
//! `smol::process` does not spawn its own reaper thread.

use crate::hotreload::{
  file_watcher::FileWatcher,
  files,
  hotproject::{HotProject, HotProjectState, HotProjectStoreData},
};

use postcard::to_allocvec;
use smol::net::unix::UnixDatagram;
use smol::process::{Child, Stdio};
use std::io::Error;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

/// Entry point of the generated wrapper binary.
///
/// With `NO_HOT` set in the environment the wrapper does not start the hot-reload loop:
/// it runs the app binary exactly once and exits with that process's exit code.
pub fn app(data_path: &str) {
  let server = HotProjectServer::new(data_path).unwrap();
  if std::env::var_os("NO_HOT").is_some() {
    std::process::exit(server.run_once().unwrap_or(1));
  }
  server.run().unwrap();
}

/// Maps a finished child process to a portable shell-style exit code.
fn exit_code(status: ExitStatus) -> i32 {
  status
    .code()
    .or_else(|| status.signal().map(|signal| 128 + signal))
    .unwrap_or(1)
}

pub struct HotProjectServer {
  watch_src: FileWatcher,
  project: HotProject,
  fd: UnixDatagram,
  sock_path: String,
}

impl HotProjectServer {
  pub fn new(data_path: &str) -> Result<Self, Error> {
    let store = {
      let path = PathBuf::from(data_path);
      toml::de::from_str::<HotProjectStoreData>(&std::fs::read_to_string(path)?)
        .map_err(Error::other)?
    };
    let mut watch_src = FileWatcher::new();
    watch_src.files = store.watch_src;
    let sock_path = files::data::project_sock_path(&store.project);

    let fd = UnixDatagram::unbound()?;
    Ok(HotProjectServer {
      watch_src,
      project: store.project,
      fd,
      sock_path: sock_path.to_string_lossy().to_string(),
    })
  }
  async fn send_state(&self, state: HotProjectState) -> Option<()> {
    let data = to_allocvec(&state).ok()?;
    self
      .fd
      .send_to(data.as_slice(), &self.sock_path)
      .await
      .ok()?;
    Some(())
  }
  pub fn run(mut self) -> Result<(), Error> {
    let ex = smol::Executor::new();
    ex.spawn(smol::process::driver()).detach();
    smol::block_on(ex.run(self.run_async()))
  }
  /// Runs the app binary once without starting the hot-reload loop and returns its exit
  /// code (`NO_HOT` mode).
  fn run_once(&self) -> Result<i32, Error> {
    let mut command: std::process::Command = self.project.bin_target_command();
    let status = command
      .stdin(Stdio::inherit())
      .stdout(Stdio::inherit())
      .stderr(Stdio::inherit())
      .status()?;
    Ok(exit_code(status))
  }
  async fn run_async(&mut self) -> Result<(), Error> {
    // The watchers own the OS notification handles. They must stay alive for as long as
    // the loop runs, otherwise watching silently stops.
    let (_, src_change_rx) = self.watch_src.new_channel();
    self.watch_src.run();
    println!(
      "HotProjectServer is running... {}",
      self
        .watch_src
        .files
        .iter()
        .map(|f| format!("\r\n => {} : {}", f.0.to_string_lossy(), f.1))
        .collect::<Vec<_>>()
        .join("")
    );

    let mut is_src_changed = false;
    let mut restart_count = 1;
    let mut rebuild_task = None::<Child>;
    let mut app_task = None::<Child>;

    let mut cargo_watcher = FileWatcher::new();
    for f in {
      let mut files = vec![self.project.root_dir.join("Cargo.toml")];
      if self.project.is_workspace {
        files.push(self.project.workspace_dir.join("Cargo.toml"));
        files.push(self.project.workspace_dir.join("Cargo.lock"));
      } else {
        files.push(self.project.root_dir.join("Cargo.lock"));
      }
      files
    } {
      if !std::fs::exists(&f).unwrap() {
        panic!("{:?} not exists", f);
      };
      cargo_watcher.files.insert(f.clone(), false);
    }
    let (_, cargo_watch_rx) = cargo_watcher.new_channel();
    cargo_watcher.run();

    enum LoopEvent {
      Cargo(notify::Event),
      Src(notify::Event),
      Tick,
    }

    // `cargo_watcher` lives for the whole loop: dropping it stops watching Cargo files.
    loop {
      use HotProjectState::*;
      let next = smol::future::race(
        smol::future::race(
          async { cargo_watch_rx.recv().await.map(LoopEvent::Cargo) },
          async { src_change_rx.recv().await.map(LoopEvent::Src) },
        ),
        async {
          smol::Timer::after(Duration::from_millis(100)).await;
          Ok(LoopEvent::Tick)
        },
      )
      .await;
      let Ok(next) = next else {
        return Err(Error::other("hot-reload watch channel closed"));
      };

      match next {
        LoopEvent::Cargo(evt) => {
          if evt.kind.is_modify() {
            if let Some(mut child) = rebuild_task.take() {
              child.kill().ok();
              child.status().await.ok();
            };
            if let Some(mut child) = app_task.take() {
              child.kill().ok();
              child.status().await.ok();
            };
            return Err(Error::other(format!("{:?} changed", evt.paths)));
          };
        }
        LoopEvent::Src(evt) => {
          if !is_src_changed
            && evt.kind.is_modify()
            && evt
              .paths
              .iter()
              .find(|p| p.extension().is_some_and(|ext| ext == "rs"))
              .is_some()
          {
            self.send_state(SourceChanged).await;
            is_src_changed = true;
          };
        }
        LoopEvent::Tick => {
          if is_src_changed {
            if let Some(mut child) = rebuild_task.take() {
              child.kill().ok();
              child.status().await.ok();
              continue;
            };
            self.send_state(Rebuilding).await;
            rebuild_task = {
              let mut command: smol::process::Command = self.project.rebuild_command().into();
              command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
            };
            is_src_changed = false;
            continue;
          };

          if let Some(child) = rebuild_task.as_mut() {
            if let Ok(Some(status)) = child.try_status() {
              if status.success()
                && let Some(version) = self.project.clone_lib()
              {
                restart_count = if let Some(task) = app_task.as_mut()
                  && let Ok(None) = task.try_status()
                {
                  1
                } else {
                  2
                };
                self.send_state(BuildSuccess(version)).await;
              } else {
                self.send_state(BuildFailed).await;
              }
              rebuild_task.take();
            }
            continue;
          };

          match app_task.as_mut() {
            Some(child) => {
              if let Ok(Some(_)) = child.try_status() {
                app_task.take();
              }
            }
            None => {
              if restart_count > 0 {
                restart_count -= 1;
                let mut command: smol::process::Command = self.project.bin_target_command().into();
                app_task = command
                  .stdin(Stdio::inherit())
                  .stdout(Stdio::inherit())
                  .stderr(Stdio::inherit())
                  .spawn()
                  .ok();
              }
            }
          }
        }
      }
    }
  }
}
