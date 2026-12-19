//! Concurrent Windows Named Pipe accept loop with clean shutdown.
//!
//! Spawns a lightweight worker thread per accepted client connection and
//! immediately creates the next pipe instance so multi-window hosts (Word,
//! VS Code, Explorer) never block one another.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hallelujah_protocol::{NamedPipeServer, PipeRequest, PipeResponse, ProtocolError};

use crate::dispatcher::{ServerDispatcher, UiSink};
use crate::logger::DiagLogger;

/// Default poll interval for checking the shutdown flag inside `accept()` and `read_request()`.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Handle to a running background Named Pipe accept loop.
pub struct PipeServerHandle {
    pipe_name: String,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl PipeServerHandle {
    /// Returns the Named Pipe path the server is listening on.
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Returns a clone of the shared shutdown flag.
    pub fn shutdown_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Signals the server loop and all client worker threads to stop.
    pub fn request_stop(&self) {
        self.shutdown.store(true, Ordering::Release);
    }

    /// Requests shutdown and waits for the accept loop and worker threads to exit.
    pub fn stop(mut self) {
        self.request_stop();
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipeServerHandle {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

/// Configuration for [`PipeServerLoop`].
pub struct PipeServerLoop<U: UiSink + 'static> {
    pipe_name: String,
    dispatcher: Arc<ServerDispatcher<U>>,
    shutdown: Arc<AtomicBool>,
    poll_interval: Duration,
    logger: Option<Arc<DiagLogger>>,
}

impl<U: UiSink + 'static> PipeServerLoop<U> {
    /// Creates a new accept loop listening on `pipe_name`.
    pub fn new(
        pipe_name: impl Into<String>,
        dispatcher: Arc<ServerDispatcher<U>>,
        shutdown: Arc<AtomicBool>,
    ) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            dispatcher,
            shutdown,
            poll_interval: DEFAULT_POLL_INTERVAL,
            logger: None,
        }
    }

    /// Overrides the accept/read poll timeout used to observe shutdown signals.
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval.max(Duration::from_millis(10));
        self
    }

    /// Attaches an optional opt-in diagnostic logger.
    pub fn with_logger(mut self, logger: Option<Arc<DiagLogger>>) -> Self {
        self.logger = logger;
        self
    }

    /// Runs the accept loop on the current thread until `shutdown` becomes `true`.
    ///
    /// Returns immediately with an error if the initial pipe instance cannot be created.
    pub fn run(self) -> Result<(), ProtocolError> {
        let first_instance = NamedPipeServer::create(&self.pipe_name)?;
        run_accept_loop(
            self.pipe_name,
            first_instance,
            self.dispatcher,
            self.shutdown,
            self.poll_interval,
            self.logger,
        );
        Ok(())
    }

    /// Creates the first pipe instance synchronously and runs the accept loop on a
    /// dedicated background thread so callers can connect immediately without racing startup.
    pub fn spawn(self) -> Result<PipeServerHandle, ProtocolError> {
        let first_instance = NamedPipeServer::create(&self.pipe_name)?;
        let pipe_name = self.pipe_name.clone();
        let shutdown = Arc::clone(&self.shutdown);
        let loop_pipe_name = self.pipe_name;
        let dispatcher = self.dispatcher;
        let loop_shutdown = self.shutdown;
        let poll_interval = self.poll_interval;
        let logger = self.logger;

        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let accept_thread = thread::Builder::new()
            .name("hallelujah-pipe-accept".to_owned())
            .spawn(move || {
                let _ = ready_tx.send(());
                run_accept_loop(
                    loop_pipe_name,
                    first_instance,
                    dispatcher,
                    loop_shutdown,
                    poll_interval,
                    logger,
                );
            })
            .map_err(ProtocolError::Io)?;

        let _ = ready_rx.recv();
        Ok(PipeServerHandle {
            pipe_name,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }
}

/// Convenience helper that runs [`PipeServerLoop`] synchronously on the calling thread.
pub fn run_pipe_server<U: UiSink + 'static>(
    pipe_name: impl Into<String>,
    dispatcher: Arc<ServerDispatcher<U>>,
    shutdown: Arc<AtomicBool>,
) -> Result<(), ProtocolError> {
    PipeServerLoop::new(pipe_name, dispatcher, shutdown).run()
}

fn run_accept_loop<U: UiSink + 'static>(
    pipe_name: String,
    first_instance: NamedPipeServer,
    dispatcher: Arc<ServerDispatcher<U>>,
    shutdown: Arc<AtomicBool>,
    poll_interval: Duration,
    logger: Option<Arc<DiagLogger>>,
) {
    let mut next_instance = Some(first_instance);
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut client_seq: u64 = 0;

    while !shutdown.load(Ordering::Acquire) {
        prune_finished_workers(&mut workers);

        let server = match next_instance.take() {
            Some(instance) => instance,
            None => match NamedPipeServer::create(&pipe_name) {
                Ok(instance) => instance,
                Err(_) => {
                    thread::sleep(poll_interval);
                    continue;
                }
            },
        };

        match server.accept(Some(poll_interval)) {
            Ok(()) => {
                // Immediately prepare the next listening instance before handling
                // requests so concurrent clients do not stall.
                if !shutdown.load(Ordering::Acquire) {
                    if let Ok(instance) = NamedPipeServer::create(&pipe_name) {
                        next_instance = Some(instance);
                    }
                }

                client_seq = client_seq.wrapping_add(1);
                if let Some(log) = &logger {
                    log.log("pipe", &format!("client#{client_seq} connected"));
                }
                let worker_dispatcher = Arc::clone(&dispatcher);
                let worker_shutdown = Arc::clone(&shutdown);
                let worker_logger = logger.clone();
                let worker_seq = client_seq;
                let thread_name = format!("hallelujah-pipe-client-{worker_seq}");
                if let Ok(handle) = thread::Builder::new().name(thread_name).spawn(move || {
                    serve_client(
                        worker_seq,
                        server,
                        &worker_dispatcher,
                        &worker_shutdown,
                        poll_interval,
                        worker_logger.as_deref(),
                    );
                }) {
                    workers.push(handle);
                }
            }
            Err(ProtocolError::Timeout) => {
                // Reuse the already-created listening instance on timeout.
                next_instance = Some(server);
            }
            Err(_) => {
                // Drop broken instance and retry cleanly.
                if !shutdown.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    drop(next_instance);
    for worker in workers {
        let _ = worker.join();
    }
}

fn request_session_id(request: &PipeRequest) -> Option<u32> {
    match request {
        PipeRequest::Ping { .. } => None,
        PipeRequest::SessionActivate { session_id, .. }
        | PipeRequest::SessionDeactivate { session_id }
        | PipeRequest::FocusLost { session_id }
        | PipeRequest::TakeClick { session_id, .. }
        | PipeRequest::CaretUpdate { session_id, .. }
        | PipeRequest::KeyEvent { session_id, .. } => Some(*session_id),
    }
}

fn serve_client<U: UiSink>(
    client_seq: u64,
    mut server: NamedPipeServer,
    dispatcher: &ServerDispatcher<U>,
    shutdown: &AtomicBool,
    poll_interval: Duration,
    logger: Option<&DiagLogger>,
) {
    let mut observed_sessions: HashSet<u32> = HashSet::new();
    let mut disconnect_reason = "shutdown";

    while !shutdown.load(Ordering::Acquire) {
        let request = match server.read_request(Some(poll_interval)) {
            Ok(req) => req,
            Err(ProtocolError::Timeout) => continue,
            Err(ProtocolError::Io(_)) => {
                disconnect_reason = "io_eof_or_error";
                break;
            }
            Err(err) => {
                disconnect_reason = "protocol_error";
                if let Some(log) = logger {
                    log.log("pipe", &format!("client#{client_seq} decode failed: {err}"));
                }
                let resp = PipeResponse::Error {
                    code: 400,
                    message: err.to_string(),
                };
                let _ = server.write_response(&resp, Some(poll_interval));
                break;
            }
        };

        if let Some(session_id) = request_session_id(&request) {
            observed_sessions.insert(session_id);
        }

        let response = dispatcher.handle_client_request(client_seq, request);
        if server
            .write_response(&response, Some(Duration::from_millis(200)))
            .is_err()
        {
            disconnect_reason = "write_error";
            break;
        }
    }

    let mut session_ids: Vec<u32> = observed_sessions.into_iter().collect();
    session_ids.sort_unstable();
    let cleaned_sessions = dispatcher.disconnect_sessions(client_seq, &session_ids);

    if let Some(log) = logger {
        log.log(
            "pipe",
            &format!(
                "client#{client_seq} disconnected reason={disconnect_reason} observed={session_ids:?} cleaned={cleaned_sessions:?}"
            ),
        );
    }

    // FlushFileBuffers can block shutdown indefinitely if a client stops reading.
    server.disconnect();
}

fn prune_finished_workers(workers: &mut Vec<JoinHandle<()>>) {
    let mut i = 0;
    while i < workers.len() {
        if workers[i].is_finished() {
            let handle = workers.swap_remove(i);
            let _ = handle.join();
        } else {
            i += 1;
        }
    }
}
