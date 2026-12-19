//! Backend server library for `HallelujahIME.exe`.
//!
//! Splits portable path resolution, single-instance locking, headless request
//! dispatching, and the concurrent Named Pipe accept loop so the server can be
//! integration-tested without spinning up Win32 UI or system tray windows.

pub mod dispatcher;
pub mod logger;
pub mod paths;
pub mod pipe_loop;
pub mod single_instance;

pub use dispatcher::{NoopUiSink, ServerDispatcher, UiSink};
pub use logger::{DiagLogger, DEBUG_FLAG_FILE, SERVER_LOG_FILE, TSF_DEBUG_FLAG_FILE};
pub use paths::AppPaths;
pub use pipe_loop::{run_pipe_server, PipeServerHandle, PipeServerLoop};
pub use single_instance::SingleInstanceGuard;
