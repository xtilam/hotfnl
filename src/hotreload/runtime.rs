//! Shared smol executor for the hot-reload runtime.
//!
//! Every asynchronous hot-reload task runs on this executor. It uses a fixed number of
//! worker threads ([`WORKER_THREADS`]) so hot reloading never grows the thread count
//! beyond the budget.

use std::future::Future;
use std::sync::{LazyLock, OnceLock};

use smol::Executor;

/// Number of worker threads owned by the hot-reload runtime.
pub const WORKER_THREADS: usize = 3;

static EXECUTOR: LazyLock<Executor<'static>> = LazyLock::new(Executor::new);
static STARTED: OnceLock<()> = OnceLock::new();

/// Spawns a task on the shared executor, starting it on first use.
pub fn spawn(fut: impl Future<Output = ()> + Send + 'static) {
  ensure_started();
  EXECUTOR.spawn(fut).detach();
}

/// Starts the worker threads. Calling it more than once is a no-op.
pub fn ensure_started() {
  if STARTED.set(()).is_err() {
    return;
  }

  for i in 0..WORKER_THREADS {
    std::thread::Builder::new()
      .name(format!("hotfnl-rt-{i}"))
      .spawn(|| smol::block_on(EXECUTOR.run(smol::future::pending::<()>())))
      .expect("failed to spawn hotfnl runtime worker");
  }
}
