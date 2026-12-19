//! Zero-panic binary encoder and decoder for Protocol v1 (Little-Endian).

use std::io::{Read, Write};

use crate::types::{
    msg_type, KeyAction, KeyModifiers, PipeRequest, PipeResponse, ProtocolError, FRAME_HEADER_LEN,
    MAX_FRAME_PAYLOAD, MAX_STRING_LEN, PROTOCOL_VERSION,
};

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, len: usize, field: &'static str) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(ProtocolError::TruncatedPayload { field })?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(ProtocolError::TruncatedPayload { field })?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self, field: &'static str) -> Result<u8, ProtocolError> {
        Ok(self.take(1, field)?[0])
    }

    fn read_bool(&mut self, field: &'static str) -> Result<bool, ProtocolError> {
        match self.read_u8(field)? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(ProtocolError::InvalidBool { field, value }),
        }
    }

    fn read_u16(&mut self, field: &'static str) -> Result<u16, ProtocolError> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self, field: &'static str) -> Result<u32, ProtocolError> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self, field: &'static str) -> Result<i32, ProtocolError> {
        let b = self.take(4, field)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self, field: &'static str) -> Result<u64, ProtocolError> {
        let b = self.take(8, field)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string(&mut self, field: &'static str) -> Result<String, ProtocolError> {
        let len = self.read_u16(field)? as usize;
        let bytes = self.take(len, field)?;
        let s = std::str::from_utf8(bytes).map_err(|_| ProtocolError::InvalidUtf8)?;
        Ok(s.to_owned())
    }

    fn finish(self) -> Result<(), ProtocolError> {
        let rem = self.remaining();
        if rem != 0 {
            return Err(ProtocolError::TrailingBytes(rem));
        }
        Ok(())
    }
}

fn push_string(out: &mut Vec<u8>, s: &str) -> Result<(), ProtocolError> {
    let len = s.len();
    if len > MAX_STRING_LEN {
        return Err(ProtocolError::StringTooLong {
            len,
            max: MAX_STRING_LEN,
        });
    }
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn finalize_frame(msg_type_byte: u8, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            len: payload.len(),
            max: MAX_FRAME_PAYLOAD,
        });
    }
    let total =
        FRAME_HEADER_LEN
            .checked_add(payload.len())
            .ok_or(ProtocolError::PayloadTooLarge {
                len: payload.len(),
                max: MAX_FRAME_PAYLOAD,
            })?;
    let mut frame = Vec::with_capacity(total);
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.push(PROTOCOL_VERSION);
    frame.push(msg_type_byte);
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Validate and parse the 6-byte frame header into `(payload_len, version, msg_type)`.
pub fn decode_header(header: &[u8; FRAME_HEADER_LEN]) -> Result<(usize, u8, u8), ProtocolError> {
    let payload_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let version = header[4];
    let msg_type_byte = header[5];

    if payload_len > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            len: payload_len,
            max: MAX_FRAME_PAYLOAD,
        });
    }
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    Ok((payload_len, version, msg_type_byte))
}

fn split_frame(frame: &[u8]) -> Result<(u8, u8, &[u8]), ProtocolError> {
    if frame.len() < FRAME_HEADER_LEN {
        return Err(ProtocolError::FrameTooShort {
            actual: frame.len(),
            expected_min: FRAME_HEADER_LEN,
        });
    }
    let header: &[u8; FRAME_HEADER_LEN] =
        frame[..FRAME_HEADER_LEN]
            .try_into()
            .map_err(|_| ProtocolError::FrameTooShort {
                actual: frame.len(),
                expected_min: FRAME_HEADER_LEN,
            })?;
    let (declared_len, version, msg_type_byte) = decode_header(header)?;
    let payload = &frame[FRAME_HEADER_LEN..];
    if payload.len() != declared_len {
        return Err(ProtocolError::LengthMismatch {
            declared: declared_len,
            actual: payload.len(),
        });
    }
    Ok((version, msg_type_byte, payload))
}

/// Encode a [`PipeRequest`] into a length-prefixed Protocol v1 binary frame.
pub fn encode_request(req: &PipeRequest) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = Vec::new();
    match req {
        PipeRequest::SessionActivate {
            session_id,
            pid,
            process_name,
        } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
            payload.extend_from_slice(&pid.to_le_bytes());
            push_string(&mut payload, process_name)?;
        }
        PipeRequest::SessionDeactivate { session_id } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
        }
        PipeRequest::KeyEvent {
            session_id,
            vk,
            scan_code,
            unicode_char,
            modifiers,
            is_key_down,
        } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
            payload.extend_from_slice(&vk.to_le_bytes());
            payload.extend_from_slice(&scan_code.to_le_bytes());
            payload.extend_from_slice(&unicode_char.to_le_bytes());
            payload.push(modifiers.bits());
            payload.push(u8::from(*is_key_down));
        }
        PipeRequest::CaretUpdate {
            session_id,
            left,
            top,
            right,
            bottom,
            dpi,
            hwnd,
        } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
            payload.extend_from_slice(&left.to_le_bytes());
            payload.extend_from_slice(&top.to_le_bytes());
            payload.extend_from_slice(&right.to_le_bytes());
            payload.extend_from_slice(&bottom.to_le_bytes());
            payload.extend_from_slice(&dpi.to_le_bytes());
            payload.extend_from_slice(&hwnd.to_le_bytes());
        }
        PipeRequest::FocusLost { session_id } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
        }
        PipeRequest::TakeClick {
            session_id,
            revision,
        } => {
            payload.extend_from_slice(&session_id.to_le_bytes());
            payload.extend_from_slice(&revision.to_le_bytes());
        }
        PipeRequest::Ping { seq } => {
            payload.extend_from_slice(&seq.to_le_bytes());
        }
    }
    finalize_frame(req.msg_type(), &payload)
}

/// Decode a Protocol v1 request from already-split `(version, msg_type, payload)` parts.
pub fn decode_request_parts(
    version: u8,
    msg_type_byte: u8,
    payload: &[u8],
) -> Result<PipeRequest, ProtocolError> {
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            len: payload.len(),
            max: MAX_FRAME_PAYLOAD,
        });
    }

    let mut cur = Cursor::new(payload);
    let req = match msg_type_byte {
        msg_type::SESSION_ACTIVATE => PipeRequest::SessionActivate {
            session_id: cur.read_u32("session_id")?,
            pid: cur.read_u32("pid")?,
            process_name: cur.read_string("process_name")?,
        },
        msg_type::SESSION_DEACTIVATE => PipeRequest::SessionDeactivate {
            session_id: cur.read_u32("session_id")?,
        },
        msg_type::KEY_EVENT => PipeRequest::KeyEvent {
            session_id: cur.read_u32("session_id")?,
            vk: cur.read_u16("vk")?,
            scan_code: cur.read_u16("scan_code")?,
            unicode_char: cur.read_u32("unicode_char")?,
            modifiers: KeyModifiers::from_bits_raw(cur.read_u8("modifiers")?),
            is_key_down: cur.read_bool("is_key_down")?,
        },
        msg_type::CARET_UPDATE => PipeRequest::CaretUpdate {
            session_id: cur.read_u32("session_id")?,
            left: cur.read_i32("left")?,
            top: cur.read_i32("top")?,
            right: cur.read_i32("right")?,
            bottom: cur.read_i32("bottom")?,
            dpi: cur.read_u32("dpi")?,
            hwnd: cur.read_u64("hwnd")?,
        },
        msg_type::FOCUS_LOST => PipeRequest::FocusLost {
            session_id: cur.read_u32("session_id")?,
        },
        msg_type::TAKE_CLICK => PipeRequest::TakeClick {
            session_id: cur.read_u32("session_id")?,
            revision: cur.read_u64("revision")?,
        },
        msg_type::PING => PipeRequest::Ping {
            seq: cur.read_u32("seq")?,
        },
        msg_type::ACK | msg_type::KEY_RESPONSE | msg_type::PONG | msg_type::ERROR => {
            return Err(ProtocolError::UnexpectedMessageType {
                expected_kind: "request",
                got: msg_type_byte,
            });
        }
        other => return Err(ProtocolError::UnknownMessageType(other)),
    };
    cur.finish()?;
    Ok(req)
}

/// Decode a complete binary frame into a [`PipeRequest`].
pub fn decode_request(frame: &[u8]) -> Result<PipeRequest, ProtocolError> {
    let (version, msg_type_byte, payload) = split_frame(frame)?;
    decode_request_parts(version, msg_type_byte, payload)
}

/// Encode a [`PipeResponse`] into a length-prefixed Protocol v1 binary frame.
pub fn encode_response(resp: &PipeResponse) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = Vec::new();
    match resp {
        PipeResponse::Ack => {}
        PipeResponse::KeyResponse {
            action,
            text,
            cursor_pos,
            show_candidates,
        } => {
            payload.push(action.as_u8());
            push_string(&mut payload, text)?;
            payload.extend_from_slice(&cursor_pos.to_le_bytes());
            payload.push(u8::from(*show_candidates));
        }
        PipeResponse::Pong { seq } => {
            payload.extend_from_slice(&seq.to_le_bytes());
        }
        PipeResponse::Error { code, message } => {
            payload.extend_from_slice(&code.to_le_bytes());
            push_string(&mut payload, message)?;
        }
    }
    finalize_frame(resp.msg_type(), &payload)
}

/// Decode a Protocol v1 response from already-split `(version, msg_type, payload)` parts.
pub fn decode_response_parts(
    version: u8,
    msg_type_byte: u8,
    payload: &[u8],
) -> Result<PipeResponse, ProtocolError> {
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            len: payload.len(),
            max: MAX_FRAME_PAYLOAD,
        });
    }

    let mut cur = Cursor::new(payload);
    let resp = match msg_type_byte {
        msg_type::ACK => PipeResponse::Ack,
        msg_type::KEY_RESPONSE => {
            let raw_action = cur.read_u8("action")?;
            let action = KeyAction::try_from_u8(raw_action)
                .ok_or(ProtocolError::InvalidKeyAction(raw_action))?;
            PipeResponse::KeyResponse {
                action,
                text: cur.read_string("text")?,
                cursor_pos: cur.read_u16("cursor_pos")?,
                show_candidates: cur.read_bool("show_candidates")?,
            }
        }
        msg_type::PONG => PipeResponse::Pong {
            seq: cur.read_u32("seq")?,
        },
        msg_type::ERROR => PipeResponse::Error {
            code: cur.read_u16("code")?,
            message: cur.read_string("message")?,
        },
        msg_type::SESSION_ACTIVATE
        | msg_type::SESSION_DEACTIVATE
        | msg_type::KEY_EVENT
        | msg_type::CARET_UPDATE
        | msg_type::FOCUS_LOST
        | msg_type::TAKE_CLICK
        | msg_type::PING => {
            return Err(ProtocolError::UnexpectedMessageType {
                expected_kind: "response",
                got: msg_type_byte,
            });
        }
        other => return Err(ProtocolError::UnknownMessageType(other)),
    };
    cur.finish()?;
    Ok(resp)
}

/// Decode a complete binary frame into a [`PipeResponse`].
pub fn decode_response(frame: &[u8]) -> Result<PipeResponse, ProtocolError> {
    let (version, msg_type_byte, payload) = split_frame(frame)?;
    decode_response_parts(version, msg_type_byte, payload)
}

/// Read a single complete validated frame from any synchronous [`Read`] stream.
pub fn read_frame_from<R: Read>(reader: &mut R) -> Result<Vec<u8>, ProtocolError> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    reader.read_exact(&mut header)?;
    let (payload_len, _, _) = decode_header(&header)?;
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + payload_len);
    frame.extend_from_slice(&header);
    frame.resize(FRAME_HEADER_LEN + payload_len, 0);
    if payload_len > 0 {
        reader.read_exact(&mut frame[FRAME_HEADER_LEN..])?;
    }
    Ok(frame)
}

/// Write a complete frame to any synchronous [`Write`] stream and flush it.
pub fn write_frame_to<W: Write>(writer: &mut W, frame: &[u8]) -> Result<(), ProtocolError> {
    writer.write_all(frame)?;
    writer.flush()?;
    Ok(())
}
