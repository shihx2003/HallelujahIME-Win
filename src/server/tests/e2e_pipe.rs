//! End-to-end Named Pipe integration test exercising the real dictionary assets,
//! `ServerDispatcher`, `PipeServerLoop`, mock `UiSink`, and `NamedPipeClient`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hallelujah_engine::{vk, Engine, EngineConfig};
use hallelujah_protocol::{
    CaretRect, KeyAction, KeyModifiers, NamedPipeClient, PanelSnapshot, PipeRequest, PipeResponse,
};
use hallelujah_server::{AppPaths, PipeServerLoop, ServerDispatcher, UiSink};

#[derive(Default)]
struct RecordingUi {
    snapshots: Mutex<Vec<(PanelSnapshot, Option<CaretRect>)>>,
    carets: Mutex<Vec<CaretRect>>,
    hide_count: Mutex<usize>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RecordingUi {
    fn last_snapshot(&self) -> Option<(PanelSnapshot, Option<CaretRect>)> {
        lock(&self.snapshots).last().cloned()
    }

    fn hide_count(&self) -> usize {
        *lock(&self.hide_count)
    }

    fn last_caret(&self) -> Option<CaretRect> {
        lock(&self.carets).last().copied()
    }
}

impl UiSink for RecordingUi {
    fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>) {
        lock(&self.snapshots).push((snapshot, caret));
    }

    fn update_caret(&self, caret: CaretRect) {
        lock(&self.carets).push(caret);
    }

    fn hide_panel(&self) {
        *lock(&self.hide_count) += 1;
    }
}

fn unique_test_pipe_name() -> String {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(r"\\.\pipe\HallelujahIME-Win-Test-{pid}-{nanos}")
}

fn key_down(session_id: u32, vk_code: u16, ch: char) -> PipeRequest {
    PipeRequest::KeyEvent {
        session_id,
        vk: vk_code,
        scan_code: 0,
        unicode_char: u32::from(ch),
        modifiers: KeyModifiers::NONE,
        is_key_down: true,
    }
}

fn type_word(
    client: &NamedPipeClient,
    session_id: u32,
    word: &str,
    latencies_us: &mut Vec<f64>,
) -> PipeResponse {
    let mut last = PipeResponse::Ack;
    for ch in word.chars() {
        let req = key_down(session_id, ch.to_ascii_uppercase() as u16, ch);
        let started = Instant::now();
        last = client.transact(&req, 500).expect("key transact");
        latencies_us.push(started.elapsed().as_secs_f64() * 1_000_000.0);
    }
    last
}

fn repo_assets_dir() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let paths = AppPaths::resolve_from_exe_dir(&manifest_dir);
    paths.assets_dir
}

#[test]
fn end_to_end_named_pipe_engine_and_ui_flow() {
    let assets_dir = repo_assets_dir();
    let config = EngineConfig::from_assets_dir(&assets_dir);
    let engine = Arc::new(Engine::open_blocking(&config).expect("open real assets engine"));
    let ui = Arc::new(RecordingUi::default());
    let dispatcher = Arc::new(ServerDispatcher::new(
        Arc::clone(&engine),
        Arc::clone(&ui),
        None,
        true,
    ));

    let pipe_name = unique_test_pipe_name();
    let shutdown = Arc::new(AtomicBool::new(false));
    let handle = PipeServerLoop::new(&pipe_name, Arc::clone(&dispatcher), Arc::clone(&shutdown))
        .with_poll_interval(Duration::from_millis(25))
        .spawn()
        .expect("spawn pipe server");

    let client = NamedPipeClient::connect(&pipe_name, 500).expect("client connect");
    let mut latencies_us = Vec::new();

    // 1. Ping -> Pong
    let t0 = Instant::now();
    let pong = client
        .transact(&PipeRequest::Ping { seq: 101 }, 500)
        .expect("ping transact");
    latencies_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    assert_eq!(pong, PipeResponse::Pong { seq: 101 });

    // 2. SessionActivate
    let act = client
        .transact(
            &PipeRequest::SessionActivate {
                session_id: 1,
                pid: std::process::id(),
                process_name: "e2e_test.exe".to_owned(),
            },
            500,
        )
        .expect("activate");
    assert_eq!(act, PipeResponse::Ack);

    // 3. Typing "alg" updates composition and populates panel containing "algorithm" + annotation.
    let alg_resp = type_word(&client, 1, "alg", &mut latencies_us);
    assert_eq!(
        alg_resp,
        PipeResponse::KeyResponse {
            action: KeyAction::UpdateComposition,
            text: "alg".to_owned(),
            cursor_pos: 3,
            show_candidates: true,
        }
    );
    let (alg_snapshot, _) = ui.last_snapshot().expect("panel snapshot after alg");
    let alg_idx = alg_snapshot
        .candidates
        .iter()
        .position(|c| c.word == "algorithm")
        .expect("algorithm must appear for prefix 'alg'");

    // CaretUpdate forwards to UI while composing.
    let caret = CaretRect::new(320, 480, 322, 504, 144);
    let caret_resp = client
        .transact(
            &PipeRequest::CaretUpdate {
                session_id: 1,
                left: caret.left,
                top: caret.top,
                right: caret.right,
                bottom: caret.bottom,
                dpi: caret.dpi,
                hwnd: 0xDEAD,
            },
            500,
        )
        .expect("caret update");
    assert_eq!(caret_resp, PipeResponse::Ack);
    assert_eq!(ui.last_caret(), Some(caret));

    // Move selection right onto "algorithm" and confirm IPA/Chinese annotation.
    for _ in 0..alg_idx {
        let nav_resp = client
            .transact(
                &PipeRequest::KeyEvent {
                    session_id: 1,
                    vk: vk::RIGHT,
                    scan_code: 0,
                    unicode_char: 0,
                    modifiers: KeyModifiers::NONE,
                    is_key_down: true,
                },
                500,
            )
            .expect("right arrow");
        assert!(matches!(
            nav_resp,
            PipeResponse::KeyResponse {
                action: KeyAction::UpdateComposition,
                show_candidates: true,
                ..
            }
        ));
    }
    let (selected_snap, cached_caret) = ui.last_snapshot().expect("snapshot after arrow");
    assert_eq!(selected_snap.preedit, "algorithm");
    assert_eq!(cached_caret, Some(caret));
    let annotation = selected_snap
        .active_annotation
        .as_ref()
        .expect("algorithm must carry IPA/Chinese annotation");
    assert!(
        !annotation.ipa.is_empty() || !annotation.translations.is_empty(),
        "annotation must contain IPA or Chinese translation"
    );

    // Space commits "algorithm " and hides panel.
    let hides_before_space = ui.hide_count();
    let commit_resp = client
        .transact(&key_down(1, vk::SPACE, ' '), 500)
        .expect("space commit");
    assert_eq!(
        commit_resp,
        PipeResponse::KeyResponse {
            action: KeyAction::Commit,
            text: "algorithm ".to_owned(),
            cursor_pos: 10,
            show_candidates: false,
        }
    );
    assert!(ui.hide_count() > hides_before_space);

    // 4. Pinyin reverse-lookup: "suanfa" -> candidates contain "algorithm".
    let suanfa_resp = type_word(&client, 1, "suanfa", &mut latencies_us);
    assert!(matches!(
        suanfa_resp,
        PipeResponse::KeyResponse {
            action: KeyAction::UpdateComposition,
            show_candidates: true,
            ..
        }
    ));
    let (pinyin_snap, _) = ui.last_snapshot().expect("snapshot for suanfa");
    assert!(
        pinyin_snap.candidates.iter().any(|c| c.word == "algorithm"),
        "expected 'algorithm' in pinyin candidates for 'suanfa', got: {:?}",
        pinyin_snap
            .candidates
            .iter()
            .map(|c| c.word.as_str())
            .collect::<Vec<_>>()
    );

    // Clear via Escape before typo check.
    let esc_resp = client
        .transact(
            &PipeRequest::KeyEvent {
                session_id: 1,
                vk: vk::ESCAPE,
                scan_code: 0,
                unicode_char: 0,
                modifiers: KeyModifiers::NONE,
                is_key_down: true,
            },
            500,
        )
        .expect("escape");
    assert!(matches!(
        esc_resp,
        PipeResponse::KeyResponse {
            action: KeyAction::Clear,
            show_candidates: false,
            ..
        }
    ));

    // 5. SymSpell typo correction: "conectivity" -> candidates contain "connectivity".
    let typo_resp = type_word(&client, 1, "conectivity", &mut latencies_us);
    assert!(matches!(
        typo_resp,
        PipeResponse::KeyResponse {
            action: KeyAction::UpdateComposition,
            show_candidates: true,
            ..
        }
    ));
    let (typo_snap, _) = ui.last_snapshot().expect("snapshot for conectivity");
    assert!(
        typo_snap
            .candidates
            .iter()
            .any(|c| c.word == "connectivity"),
        "expected 'connectivity' in SymSpell candidates for 'conectivity', got: {:?}",
        typo_snap
            .candidates
            .iter()
            .map(|c| c.word.as_str())
            .collect::<Vec<_>>()
    );

    // 6. FocusLost clears composition and hides UI.
    let hides_before_focus = ui.hide_count();
    let focus_resp = client
        .transact(&PipeRequest::FocusLost { session_id: 1 }, 500)
        .expect("focus lost");
    assert_eq!(focus_resp, PipeResponse::Ack);
    assert!(ui.hide_count() > hides_before_focus);

    // 7. Concurrent second client verifies accept loop never blocks.
    let client2 = NamedPipeClient::connect(&pipe_name, 500).expect("second client connect");
    assert_eq!(
        client2
            .transact(&PipeRequest::Ping { seq: 202 }, 500)
            .expect("client2 ping"),
        PipeResponse::Pong { seq: 202 }
    );
    assert_eq!(
        client
            .transact(&PipeRequest::Ping { seq: 303 }, 500)
            .expect("client1 ping while client2 connected"),
        PipeResponse::Pong { seq: 303 }
    );

    let avg_us = latencies_us.iter().sum::<f64>() / latencies_us.len() as f64;
    let max_us = latencies_us.iter().copied().fold(0.0_f64, f64::max);
    let min_us = latencies_us.iter().copied().fold(f64::INFINITY, f64::min);
    println!(
        "[e2e_pipe] IPC+Engine round-trip ({} requests): avg={:.1} us, min={:.1} us, max={:.1} us",
        latencies_us.len(),
        avg_us,
        min_us,
        max_us
    );

    // Both TSF processes allocate local ID 1. A late caret, focus loss
    // and disconnect on the old connection must leave the new owner alone.
    type_word(&client, 1, "hydro", &mut latencies_us);
    let activate = PipeRequest::SessionActivate {
        session_id: 1,
        pid: 456,
        process_name: "other.exe".into(),
    };
    assert_eq!(client2.transact(&activate, 500).unwrap(), PipeResponse::Ack);
    type_word(&client2, 1, "al", &mut latencies_us);
    assert_eq!(dispatcher.session_count(), 2);
    let old_revision = ui.last_snapshot().unwrap().0.revision;
    assert_eq!(dispatcher.queue_click(old_revision, 0), Some((456, 1)));
    let old_click = PipeRequest::TakeClick {
        session_id: 1,
        revision: old_revision,
    };
    assert!(matches!(
        client.transact(&old_click, 500).unwrap(),
        PipeResponse::KeyResponse {
            action: KeyAction::PassThrough,
            ..
        }
    ));
    let hides = ui.hide_count();
    let old_caret = ui.last_caret();
    client
        .transact(
            &PipeRequest::CaretUpdate {
                session_id: 1,
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
                dpi: 96,
                hwnd: 0,
            },
            500,
        )
        .unwrap();
    assert_eq!(ui.last_caret(), old_caret);
    client
        .transact(&PipeRequest::FocusLost { session_id: 1 }, 500)
        .unwrap();
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(1);
    while dispatcher.session_count() != 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(dispatcher.session_count(), 1);
    let response = type_word(&client2, 1, "g", &mut latencies_us);
    assert!(matches!(response, PipeResponse::KeyResponse { text, .. } if text == "alg"));
    assert_eq!(ui.hide_count(), hides);

    // Old UI events are invalidated by the new prefix, even on the same pipe.
    assert_eq!(dispatcher.queue_click(old_revision, 0), None);
    assert!(matches!(
        client2.transact(&old_click, 500).unwrap(),
        PipeResponse::KeyResponse {
            action: KeyAction::PassThrough,
            ..
        }
    ));
    let panel = ui.last_snapshot().unwrap().0;
    let revision = panel.revision;
    let index = panel
        .candidates
        .iter()
        .position(|c| c.word == "algorithm")
        .unwrap();
    dispatcher.hover_candidate(revision, Some(index));
    let hovered = ui.last_snapshot().unwrap().0;
    assert_eq!(hovered.active_index, panel.active_index);
    assert_eq!(
        hovered.active_annotation,
        dispatcher.engine().annotation("algorithm")
    );
    dispatcher.hover_candidate(revision, None);
    assert_eq!(ui.last_snapshot().unwrap().0, panel);
    assert_eq!(dispatcher.queue_click(revision, usize::MAX), None);
    assert_eq!(dispatcher.queue_click(revision, index), Some((456, 1)));
    let click = PipeRequest::TakeClick {
        session_id: 1,
        revision,
    };
    assert!(matches!(client2.transact(&click, 500).unwrap(),
        PipeResponse::KeyResponse { action: KeyAction::Commit, text, .. } if text == "algorithm "));
    assert!(matches!(
        client2.transact(&click, 500).unwrap(),
        PipeResponse::KeyResponse {
            action: KeyAction::PassThrough,
            ..
        }
    ));
    client2
        .transact(&PipeRequest::FocusLost { session_id: 1 }, 500)
        .unwrap();
    assert_eq!(dispatcher.queue_click(revision, index), None);
    assert_eq!(ui.hide_count(), hides + 1);

    // Clean shutdown.
    drop(client2);
    shutdown.store(true, Ordering::Release);
    handle.stop();
}

#[test]
fn abrupt_client_disconnect_hides_panel() {
    let assets_dir = repo_assets_dir();
    let config = EngineConfig::from_assets_dir(&assets_dir);
    let engine = Arc::new(Engine::open_blocking(&config).expect("open real assets engine"));
    let ui = Arc::new(RecordingUi::default());
    let dispatcher = Arc::new(ServerDispatcher::new(
        Arc::clone(&engine),
        Arc::clone(&ui),
        None,
        true,
    ));

    let pipe_name = unique_test_pipe_name();
    let shutdown = Arc::new(AtomicBool::new(false));
    let handle = PipeServerLoop::new(&pipe_name, Arc::clone(&dispatcher), Arc::clone(&shutdown))
        .with_poll_interval(Duration::from_millis(25))
        .spawn()
        .expect("spawn pipe server");

    let client = NamedPipeClient::connect(&pipe_name, 500).expect("client connect");
    let act = client
        .transact(
            &PipeRequest::SessionActivate {
                session_id: 7,
                pid: std::process::id(),
                process_name: "abrupt_disconnect_test.exe".to_owned(),
            },
            500,
        )
        .expect("activate");
    assert_eq!(act, PipeResponse::Ack);

    let mut latencies_us = Vec::new();
    let resp = type_word(&client, 7, "alth", &mut latencies_us);
    assert_eq!(
        resp,
        PipeResponse::KeyResponse {
            action: KeyAction::UpdateComposition,
            text: "alth".to_owned(),
            cursor_pos: 4,
            show_candidates: true,
        }
    );

    let (snapshot, _) = ui.last_snapshot().expect("panel snapshot after alth");
    assert!(
        snapshot
            .candidates
            .iter()
            .any(|c| c.word.eq_ignore_ascii_case("alth")
                || c.word.eq_ignore_ascii_case("although")),
        "expected 'alth' or 'although' in candidates, got: {:?}",
        snapshot
            .candidates
            .iter()
            .map(|c| c.word.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(dispatcher.session_count(), 1);

    let hides_before_drop = ui.hide_count();
    // Abruptly drop client WITHOUT sending FocusLost or SessionDeactivate.
    drop(client);

    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if ui.hide_count() > hides_before_drop {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        ui.hide_count() > hides_before_drop,
        "expected HidePanel within 500ms of abrupt client disconnect"
    );
    assert_eq!(
        dispatcher.session_count(),
        0,
        "disconnected client's session must be removed from dispatcher"
    );

    shutdown.store(true, Ordering::Release);
    handle.stop();
}
