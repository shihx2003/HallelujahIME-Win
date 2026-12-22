//! Shared state models, candidate structures, and Named Pipe IPC contracts.
//! Zero dependency on Windows TSF COM or UI frameworks.

pub mod codec;
pub mod pipe;
pub mod types;

pub use codec::{
    decode_header, decode_request, decode_request_parts, decode_response, decode_response_parts,
    encode_request, encode_response, read_frame_from, write_frame_to,
};
#[cfg(windows)]
pub use pipe::{build_appcontainer_sddl, NamedPipeClient, NamedPipeServer};
pub use pipe::{current_session_id, pipe_name_for_session};
pub use types::{
    msg_type, session_pipe_path, CandidateItem, CandidateSource, CaretRect, KeyAction,
    KeyModifiers, PanelSnapshot, PipeRequest, PipeResponse, ProtocolError, SessionConfig,
    ShortcutModifiers, SwitchShortcut, WordAnnotation, FRAME_HEADER_LEN, IPC_DEFAULT_TIMEOUT_MS,
    IPC_PIPE_PREFIX, LIST_PAGE_SIZE, MAX_FRAME_PAYLOAD, MAX_STRING_LEN, PROTOCOL_VERSION,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    // Golden byte vectors shared byte-for-byte with C++20 verification test.
    const GOLDEN_SESSION_ACTIVATE: &[u8] = &[
        0x15, 0x00, 0x00, 0x00, // payload_len = 21
        0x01, // version = 1
        0x01, // msg_type = SessionActivate
        0x02, 0x00, 0x00, 0x00, // session_id = 2
        0x34, 0x12, 0x00, 0x00, // pid = 0x1234
        0x0B, 0x00, // process_name len = 11
        b'n', b'o', b't', b'e', b'p', b'a', b'd', b'.', b'e', b'x', b'e',
    ];

    const GOLDEN_KEY_EVENT: &[u8] = &[
        0x0E, 0x00, 0x00, 0x00, // payload_len = 14
        0x01, // version = 1
        0x03, // msg_type = KeyEvent
        0x01, 0x00, 0x00, 0x00, // session_id = 1
        0x41, 0x00, // vk = 0x0041 ('A')
        0x1E, 0x00, // scan_code = 0x001E
        0x61, 0x00, 0x00, 0x00, // unicode_char = 'a' (0x61)
        0x05, // modifiers = SHIFT(1) | ALT(4)
        0x01, // is_key_down = true
    ];

    const GOLDEN_CARET_UPDATE: &[u8] = &[
        0x20, 0x00, 0x00, 0x00, // payload_len = 32
        0x01, // version = 1
        0x04, // msg_type = CaretUpdate
        0x01, 0x00, 0x00, 0x00, // session_id = 1
        0xF6, 0xFF, 0xFF, 0xFF, // left = -10
        0xC8, 0x00, 0x00, 0x00, // top = 200
        0x0A, 0x00, 0x00, 0x00, // right = 10
        0xDC, 0x00, 0x00, 0x00, // bottom = 220
        0x90, 0x00, 0x00, 0x00, // dpi = 144
        0xEF, 0xCD, 0xAB, 0x89, 0x67, 0x45, 0x23, 0x01, // hwnd = 0x0123456789ABCDEF
    ];

    const GOLDEN_ACK: &[u8] = &[
        0x00, 0x00, 0x00, 0x00, // payload_len = 0
        0x01, // version = 1
        0x81, // msg_type = Ack
    ];

    const GOLDEN_KEY_RESPONSE: &[u8] = &[
        0x09, 0x00, 0x00, 0x00, // payload_len = 9
        0x01, // version = 1
        0x82, // msg_type = KeyResponse
        0x01, // action = UpdateComposition
        0x03, 0x00, // text len = 3
        b'a', b'l', b'g', // text = "alg"
        0x03, 0x00, // cursor_pos = 3
        0x01, // show_candidates = true
    ];

    const GOLDEN_ERROR: &[u8] = &[
        0x07, 0x00, 0x00, 0x00, // payload_len = 7
        0x01, // version = 1
        0xFF, // msg_type = Error
        0x2A, 0x00, // code = 42
        0x03, 0x00, // message len = 3
        b'b', b'a', b'd', // message = "bad"
    ];

    #[test]
    fn formats_session_pipe_path() {
        assert_eq!(session_pipe_path(1), r"\\.\pipe\HallelujahIME-Win-1");
        assert_eq!(pipe_name_for_session(42), r"\\.\pipe\HallelujahIME-Win-42");
    }

    #[test]
    fn golden_vectors_match_wire_spec() {
        let click = PipeRequest::TakeClick {
            session_id: 1,
            revision: 0x1122334455667788,
        };
        let bytes = [
            12, 0, 0, 0, 1, 7, 1, 0, 0, 0, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11,
        ];
        assert_eq!(encode_request(&click).unwrap(), bytes);
        assert_eq!(decode_request(&bytes).unwrap(), click);
        let act = PipeRequest::SessionActivate {
            session_id: 2,
            pid: 0x1234,
            process_name: "notepad.exe".to_owned(),
        };
        assert_eq!(encode_request(&act).unwrap(), GOLDEN_SESSION_ACTIVATE);
        assert_eq!(decode_request(GOLDEN_SESSION_ACTIVATE).unwrap(), act);

        let key = PipeRequest::KeyEvent {
            session_id: 1,
            vk: 0x0041,
            scan_code: 0x001E,
            unicode_char: b'a' as u32,
            modifiers: KeyModifiers::SHIFT | KeyModifiers::ALT,
            is_key_down: true,
        };
        assert_eq!(encode_request(&key).unwrap(), GOLDEN_KEY_EVENT);
        assert_eq!(decode_request(GOLDEN_KEY_EVENT).unwrap(), key);

        let caret = PipeRequest::CaretUpdate {
            session_id: 1,
            left: -10,
            top: 200,
            right: 10,
            bottom: 220,
            dpi: 144,
            hwnd: 0x0123_4567_89AB_CDEF,
        };
        assert_eq!(encode_request(&caret).unwrap(), GOLDEN_CARET_UPDATE);
        assert_eq!(decode_request(GOLDEN_CARET_UPDATE).unwrap(), caret);

        assert_eq!(encode_response(&PipeResponse::Ack).unwrap(), GOLDEN_ACK);
        assert_eq!(decode_response(GOLDEN_ACK).unwrap(), PipeResponse::Ack);

        let kresp = PipeResponse::KeyResponse {
            action: KeyAction::UpdateComposition,
            text: "alg".to_owned(),
            cursor_pos: 3,
            show_candidates: true,
        };
        assert_eq!(encode_response(&kresp).unwrap(), GOLDEN_KEY_RESPONSE);
        assert_eq!(decode_response(GOLDEN_KEY_RESPONSE).unwrap(), kresp);

        let err = PipeResponse::Error {
            code: 42,
            message: "bad".to_owned(),
        };
        assert_eq!(encode_response(&err).unwrap(), GOLDEN_ERROR);
        assert_eq!(decode_response(GOLDEN_ERROR).unwrap(), err);
    }

    #[test]
    fn round_trips_all_requests_and_responses() {
        let requests = vec![
            PipeRequest::SessionActivate {
                session_id: 7,
                pid: 9999,
                process_name: "winword.exe".to_owned(),
            },
            PipeRequest::SessionDeactivate { session_id: 7 },
            PipeRequest::KeyEvent {
                session_id: 7,
                vk: 0x20,
                scan_code: 0x39,
                unicode_char: '中' as u32,
                modifiers: KeyModifiers::CTRL | KeyModifiers::CAPS | KeyModifiers::WIN,
                is_key_down: false,
            },
            PipeRequest::CaretUpdate {
                session_id: 7,
                left: -1920,
                top: 0,
                right: -1918,
                bottom: 24,
                dpi: 192,
                hwnd: u64::MAX,
            },
            PipeRequest::FocusLost { session_id: 7 },
            PipeRequest::Ping { seq: 0xDEAD_BEEF },
        ];
        for req in requests {
            let encoded = encode_request(&req).unwrap();
            let decoded = decode_request(&encoded).unwrap();
            assert_eq!(decoded, req);

            let mut cursor = Cursor::new(encoded.as_slice());
            let streamed = read_frame_from(&mut cursor).unwrap();
            assert_eq!(decode_request(&streamed).unwrap(), req);
        }

        let responses = vec![
            PipeResponse::Ack,
            PipeResponse::KeyResponse {
                action: KeyAction::PassThrough,
                text: String::new(),
                cursor_pos: 0,
                show_candidates: false,
            },
            PipeResponse::KeyResponse {
                action: KeyAction::Commit,
                text: "algorithm ".to_owned(),
                cursor_pos: 10,
                show_candidates: false,
            },
            PipeResponse::KeyResponse {
                action: KeyAction::Clear,
                text: String::new(),
                cursor_pos: 0,
                show_candidates: false,
            },
            PipeResponse::KeyResponse {
                action: KeyAction::ConsumedNoChange,
                text: "测试".to_owned(),
                cursor_pos: 2,
                show_candidates: true,
            },
            PipeResponse::Pong { seq: 123_456 },
            PipeResponse::Error {
                code: 500,
                message: "internal".to_owned(),
            },
        ];
        for resp in responses {
            let encoded = encode_response(&resp).unwrap();
            let decoded = decode_response(&encoded).unwrap();
            assert_eq!(decoded, resp);
        }
    }

    #[test]
    fn rejects_malformed_and_oversized_frames() {
        // Too short
        assert!(matches!(
            decode_request(&[0, 1, 2]),
            Err(ProtocolError::FrameTooShort { .. })
        ));

        // Oversized payload header
        let mut big_header = [0u8; 6];
        big_header[..4].copy_from_slice(&((MAX_FRAME_PAYLOAD as u32) + 1).to_le_bytes());
        big_header[4] = PROTOCOL_VERSION;
        big_header[5] = msg_type::PING;
        assert!(matches!(
            decode_request(&big_header),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));

        // Wrong version
        let bad_ver = [0, 0, 0, 0, 2, msg_type::ACK];
        assert!(matches!(
            decode_response(&bad_ver),
            Err(ProtocolError::UnsupportedVersion(2))
        ));

        // Length mismatch
        let mismatch = [4, 0, 0, 0, 1, msg_type::PING, 0, 0];
        assert!(matches!(
            decode_request(&mismatch),
            Err(ProtocolError::LengthMismatch {
                declared: 4,
                actual: 2
            })
        ));

        // Trailing bytes
        let trailing = [1, 0, 0, 0, 1, msg_type::ACK, 0xAA];
        assert!(matches!(
            decode_response(&trailing),
            Err(ProtocolError::TrailingBytes(1))
        ));

        // Wrong direction message type
        let resp_as_req = [0, 0, 0, 0, 1, msg_type::ACK];
        assert!(matches!(
            decode_request(&resp_as_req),
            Err(ProtocolError::UnexpectedMessageType { .. })
        ));

        // Unknown message type
        let unknown = [0, 0, 0, 0, 1, 0x55];
        assert!(matches!(
            decode_request(&unknown),
            Err(ProtocolError::UnknownMessageType(0x55))
        ));

        // Invalid UTF-8
        let bad_utf8 = [4, 0, 0, 0, 1, msg_type::ERROR, 1, 0, 2, 0, 0xFF, 0xFE];
        // Note: declared payload len is 6, fix header to 6 bytes:
        let bad_utf8_fixed = [6, 0, 0, 0, 1, msg_type::ERROR, 1, 0, 2, 0, 0xFF, 0xFE];
        assert!(matches!(
            decode_response(&bad_utf8),
            Err(ProtocolError::LengthMismatch { .. })
        ));
        assert!(matches!(
            decode_response(&bad_utf8_fixed),
            Err(ProtocolError::InvalidUtf8)
        ));

        // Invalid KeyAction & truncated KeyResponse payload
        let bad_action = [4, 0, 0, 0, 1, msg_type::KEY_RESPONSE, 9, 0, 0, 0];
        // payload is action(1) + len(2) + cursor(2) + show(1) = 6
        let bad_action_fixed = [6, 0, 0, 0, 1, msg_type::KEY_RESPONSE, 9, 0, 0, 0, 0, 0];
        assert!(matches!(
            decode_response(&bad_action),
            Err(ProtocolError::InvalidKeyAction(9))
        ));
        assert!(matches!(
            decode_response(&bad_action_fixed),
            Err(ProtocolError::InvalidKeyAction(9))
        ));
        let truncated_key_resp = [3, 0, 0, 0, 1, msg_type::KEY_RESPONSE, 0, 0, 0];
        assert!(matches!(
            decode_response(&truncated_key_resp),
            Err(ProtocolError::TruncatedPayload { .. })
        ));

        // Invalid bool byte
        let bad_bool = [6, 0, 0, 0, 1, msg_type::KEY_RESPONSE, 0, 0, 0, 0, 0, 2];
        assert!(matches!(
            decode_response(&bad_bool),
            Err(ProtocolError::InvalidBool {
                field: "show_candidates",
                value: 2
            })
        ));

        // String exceeding u16::MAX
        let too_long = "a".repeat(MAX_STRING_LEN + 1);
        assert!(matches!(
            encode_response(&PipeResponse::Error {
                code: 1,
                message: too_long
            }),
            Err(ProtocolError::StringTooLong { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_round_trip_with_appcontainer_sddl() {
        use std::thread;
        use std::time::Duration;

        let sddl = build_appcontainer_sddl().expect("AppContainer SDDL should build");
        assert!(sddl.contains(";AC)"));
        assert!(sddl.contains("S:(ML;;NWNR;;;LW)"));

        let session = current_session_id().expect("current_session_id should succeed");
        let pipe_name = format!(
            r"\\.\pipe\HallelujahIME-Win-test-{session}-{}",
            std::process::id()
        );
        let mut server = NamedPipeServer::create(&pipe_name).expect("server create should succeed");
        let server_thread = thread::spawn(move || {
            server
                .accept(Some(Duration::from_secs(2)))
                .expect("accept should succeed");
            let req1 = server
                .read_request(Some(Duration::from_secs(2)))
                .expect("read ping");
            assert_eq!(req1, PipeRequest::Ping { seq: 77 });
            server
                .write_response(
                    &PipeResponse::Pong { seq: 77 },
                    Some(Duration::from_secs(2)),
                )
                .expect("write pong");

            let req2 = server
                .read_request(Some(Duration::from_secs(2)))
                .expect("read key");
            assert!(matches!(req2, PipeRequest::KeyEvent { .. }));
            server
                .write_response(
                    &PipeResponse::KeyResponse {
                        action: KeyAction::UpdateComposition,
                        text: "alg".to_owned(),
                        cursor_pos: 3,
                        show_candidates: true,
                    },
                    Some(Duration::from_secs(2)),
                )
                .expect("write key response");
            let _ = server.flush();
            server.disconnect();
        });

        let client = NamedPipeClient::connect(&pipe_name, 500).expect("client connect");
        let pong = client
            .transact(&PipeRequest::Ping { seq: 77 }, 500)
            .expect("ping transact");
        assert_eq!(pong, PipeResponse::Pong { seq: 77 });

        let key_resp = client
            .transact(
                &PipeRequest::KeyEvent {
                    session_id: session,
                    vk: 0x47,
                    scan_code: 0x22,
                    unicode_char: 'g' as u32,
                    modifiers: KeyModifiers::NONE,
                    is_key_down: true,
                },
                500,
            )
            .expect("key transact");
        assert_eq!(
            key_resp,
            PipeResponse::KeyResponse {
                action: KeyAction::UpdateComposition,
                text: "alg".to_owned(),
                cursor_pos: 3,
                show_candidates: true,
            }
        );

        server_thread.join().expect("server thread panicked");
    }

    #[test]
    fn switch_shortcut_round_trips_and_formats() {
        let cases = [
            (SwitchShortcut::Disabled, "off", "Off"),
            (SwitchShortcut::BothShifts, "both_shifts", "LShift + RShift"),
            (
                SwitchShortcut::default_shift_caps(),
                "shift+capslock",
                "Shift + CapsLock",
            ),
            (
                SwitchShortcut::SingleKey(SwitchShortcut::VK_CAPITAL),
                "capslock",
                "CapsLock",
            ),
            (
                SwitchShortcut::SingleKey(SwitchShortcut::VK_RMENU),
                "ralt",
                "Right Alt",
            ),
            (
                SwitchShortcut::SingleKey(SwitchShortcut::VK_RSHIFT),
                "rshift",
                "Right Shift",
            ),
            (
                SwitchShortcut::Chord {
                    modifiers: ShortcutModifiers::CTRL,
                    vk: SwitchShortcut::VK_SPACE,
                },
                "ctrl+space",
                "Ctrl + Space",
            ),
            (
                SwitchShortcut::ModifierChord(ShortcutModifiers::CTRL | ShortcutModifiers::SHIFT),
                "ctrl+shift",
                "Ctrl + Shift",
            ),
            (
                SwitchShortcut::ModifierChord(ShortcutModifiers::ALT | ShortcutModifiers::SHIFT),
                "alt+shift",
                "Alt + Shift",
            ),
            (
                SwitchShortcut::ModifierChord(ShortcutModifiers::CTRL | ShortcutModifiers::ALT),
                "ctrl+alt",
                "Ctrl + Alt",
            ),
            (
                SwitchShortcut::Chord {
                    modifiers: ShortcutModifiers::ALT,
                    vk: 0xC0,
                },
                "alt+backtick",
                "Alt + `",
            ),
        ];
        for (shortcut, ini, display) in cases {
            assert_eq!(shortcut.to_ini_value(), ini);
            assert_eq!(shortcut.display_label(), display);
            assert_eq!(SwitchShortcut::parse_ini(ini), Some(shortcut));
        }
        assert_eq!(
            SwitchShortcut::parse_ini("lshift+rshift"),
            Some(SwitchShortcut::BothShifts)
        );
        assert_eq!(SwitchShortcut::parse_ini("space"), None);
        assert_eq!(SwitchShortcut::parse_ini("ctrl"), None);
        assert_eq!(SwitchShortcut::parse_ini("shift"), None);
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_client_fails_open_when_server_missing() {
        let missing = format!(r"\\.\pipe\HallelujahIME-Win-missing-{}", std::process::id());
        assert!(NamedPipeClient::connect(&missing, 20).is_err());
    }
}
