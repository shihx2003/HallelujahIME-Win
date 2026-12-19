#include "protocol.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <cstring>
#include <limits>
#include <string_view>

namespace hallelujah::protocol {
namespace {

void AppendU8(std::vector<uint8_t>& out, uint8_t value) {
    out.push_back(value);
}

void AppendU16Le(std::vector<uint8_t>& out, uint16_t value) {
    out.push_back(static_cast<uint8_t>(value & 0xFFu));
    out.push_back(static_cast<uint8_t>((value >> 8) & 0xFFu));
}

void AppendU32Le(std::vector<uint8_t>& out, uint32_t value) {
    out.push_back(static_cast<uint8_t>(value & 0xFFu));
    out.push_back(static_cast<uint8_t>((value >> 8) & 0xFFu));
    out.push_back(static_cast<uint8_t>((value >> 16) & 0xFFu));
    out.push_back(static_cast<uint8_t>((value >> 24) & 0xFFu));
}

void AppendI32Le(std::vector<uint8_t>& out, int32_t value) {
    AppendU32Le(out, static_cast<uint32_t>(value));
}

void AppendU64Le(std::vector<uint8_t>& out, uint64_t value) {
    for (int shift = 0; shift < 64; shift += 8) {
        out.push_back(static_cast<uint8_t>((value >> shift) & 0xFFu));
    }
}

bool AppendString(std::vector<uint8_t>& out, std::string_view text) {
    if (text.size() > kMaxStringBytes) {
        return false;
    }
    AppendU16Le(out, static_cast<uint16_t>(text.size()));
    out.insert(out.end(), text.begin(), text.end());
    return true;
}

bool IsValidUtf8(std::string_view s) noexcept {
    const auto* bytes = reinterpret_cast<const uint8_t*>(s.data());
    size_t i = 0;
    const size_t n = s.size();
    while (i < n) {
        const uint8_t c = bytes[i];
        if (c <= 0x7Fu) {
            ++i;
        } else if ((c & 0xE0u) == 0xC0u) {
            if (i + 1 >= n || c < 0xC2u || (bytes[i + 1] & 0xC0u) != 0x80u) {
                return false;
            }
            i += 2;
        } else if ((c & 0xF0u) == 0xE0u) {
            if (i + 2 >= n) {
                return false;
            }
            const uint8_t c1 = bytes[i + 1];
            const uint8_t c2 = bytes[i + 2];
            if ((c1 & 0xC0u) != 0x80u || (c2 & 0xC0u) != 0x80u) {
                return false;
            }
            if (c == 0xE0u && c1 < 0xA0u) {
                return false;  // overlong
            }
            if (c == 0xEDu && c1 >= 0xA0u) {
                return false;  // UTF-16 surrogate
            }
            i += 3;
        } else if ((c & 0xF8u) == 0xF0u) {
            if (i + 3 >= n || c > 0xF4u) {
                return false;
            }
            const uint8_t c1 = bytes[i + 1];
            const uint8_t c2 = bytes[i + 2];
            const uint8_t c3 = bytes[i + 3];
            if ((c1 & 0xC0u) != 0x80u || (c2 & 0xC0u) != 0x80u || (c3 & 0xC0u) != 0x80u) {
                return false;
            }
            if (c == 0xF0u && c1 < 0x90u) {
                return false;  // overlong
            }
            if (c == 0xF4u && c1 >= 0x90u) {
                return false;  // > U+10FFFF
            }
            i += 4;
        } else {
            return false;
        }
    }
    return true;
}

class Reader {
public:
    explicit Reader(std::span<const uint8_t> data) noexcept : m_data(data) {}

    bool ReadU8(uint8_t& out) noexcept {
        if (m_pos + 1 > m_data.size()) {
            return false;
        }
        out = m_data[m_pos++];
        return true;
    }

    bool ReadBool(bool& out) noexcept {
        uint8_t raw = 0;
        if (!ReadU8(raw) || raw > 1) {
            return false;
        }
        out = (raw == 1);
        return true;
    }

    bool ReadU16(uint16_t& out) noexcept {
        if (m_data.size() - m_pos < 2) {
            return false;
        }
        out = static_cast<uint16_t>(m_data[m_pos]) |
              static_cast<uint16_t>(static_cast<uint16_t>(m_data[m_pos + 1]) << 8);
        m_pos += 2;
        return true;
    }

    bool ReadU32(uint32_t& out) noexcept {
        if (m_data.size() - m_pos < 4) {
            return false;
        }
        out = static_cast<uint32_t>(m_data[m_pos]) |
              (static_cast<uint32_t>(m_data[m_pos + 1]) << 8) |
              (static_cast<uint32_t>(m_data[m_pos + 2]) << 16) |
              (static_cast<uint32_t>(m_data[m_pos + 3]) << 24);
        m_pos += 4;
        return true;
    }

    bool ReadI32(int32_t& out) noexcept {
        uint32_t raw = 0;
        if (!ReadU32(raw)) {
            return false;
        }
        out = static_cast<int32_t>(raw);
        return true;
    }

    bool ReadU64(uint64_t& out) noexcept {
        if (m_data.size() - m_pos < 8) {
            return false;
        }
        uint64_t val = 0;
        for (int i = 0; i < 8; ++i) {
            val |= static_cast<uint64_t>(m_data[m_pos + i]) << (i * 8);
        }
        m_pos += 8;
        out = val;
        return true;
    }

    bool ReadString(std::string& out) {
        uint16_t len = 0;
        if (!ReadU16(len)) {
            return false;
        }
        if (m_data.size() - m_pos < len) {
            return false;
        }
        const std::string_view view(reinterpret_cast<const char*>(m_data.data() + m_pos), len);
        if (!IsValidUtf8(view)) {
            return false;
        }
        out.assign(view.data(), view.size());
        m_pos += len;
        return true;
    }

    bool IsFinished() const noexcept {
        return m_pos == m_data.size();
    }

private:
    std::span<const uint8_t> m_data;
    size_t m_pos = 0;
};

bool FinalizeFrame(MsgType msgType, const std::vector<uint8_t>& payload, std::vector<uint8_t>& outFrame) {
    if (payload.size() > kMaxFramePayload) {
        return false;
    }
    outFrame.clear();
    outFrame.reserve(kFrameHeaderSize + payload.size());
    AppendU32Le(outFrame, static_cast<uint32_t>(payload.size()));
    AppendU8(outFrame, kProtocolVersion);
    AppendU8(outFrame, static_cast<uint8_t>(msgType));
    outFrame.insert(outFrame.end(), payload.begin(), payload.end());
    return true;
}

bool SplitFrame(
    std::span<const uint8_t> frame,
    uint8_t& outMsgType,
    std::span<const uint8_t>& outPayload) noexcept {
    if (frame.size() < kFrameHeaderSize) {
        return false;
    }
    uint32_t payloadLen = 0;
    uint8_t version = 0;
    if (!DecodeHeader(frame.first(kFrameHeaderSize), payloadLen, version, outMsgType)) {
        return false;
    }
    const auto payload = frame.subspan(kFrameHeaderSize);
    if (payload.size() != payloadLen) {
        return false;
    }
    outPayload = payload;
    return true;
}

}  // namespace

bool DecodeHeader(
    std::span<const uint8_t> header,
    uint32_t& outPayloadLen,
    uint8_t& outVersion,
    uint8_t& outMsgType) noexcept {
    if (header.size() < kFrameHeaderSize) {
        return false;
    }
    const uint32_t payloadLen =
        static_cast<uint32_t>(header[0]) |
        (static_cast<uint32_t>(header[1]) << 8) |
        (static_cast<uint32_t>(header[2]) << 16) |
        (static_cast<uint32_t>(header[3]) << 24);
    const uint8_t version = header[4];
    const uint8_t msgType = header[5];
    if (payloadLen > kMaxFramePayload || version != kProtocolVersion) {
        return false;
    }
    outPayloadLen = payloadLen;
    outVersion = version;
    outMsgType = msgType;
    return true;
}

bool EncodeRequest(const PipeRequest& request, std::vector<uint8_t>& outFrame) noexcept {
    try {
        std::vector<uint8_t> payload;
        MsgType msgType = MsgType::Ping;

        if (const auto* activate = std::get_if<SessionActivateRequest>(&request)) {
            msgType = MsgType::SessionActivate;
            AppendU32Le(payload, activate->session_id);
            AppendU32Le(payload, activate->pid);
            if (!AppendString(payload, activate->process_name)) {
                return false;
            }
        } else if (const auto* deactivate = std::get_if<SessionDeactivateRequest>(&request)) {
            msgType = MsgType::SessionDeactivate;
            AppendU32Le(payload, deactivate->session_id);
        } else if (const auto* key = std::get_if<KeyEventRequest>(&request)) {
            msgType = MsgType::KeyEvent;
            AppendU32Le(payload, key->session_id);
            AppendU16Le(payload, key->vk);
            AppendU16Le(payload, key->scan_code);
            AppendU32Le(payload, key->unicode_char);
            AppendU8(payload, key->modifiers);
            AppendU8(payload, key->is_key_down ? 1u : 0u);
        } else if (const auto* caret = std::get_if<CaretUpdateRequest>(&request)) {
            msgType = MsgType::CaretUpdate;
            AppendU32Le(payload, caret->session_id);
            AppendI32Le(payload, caret->left);
            AppendI32Le(payload, caret->top);
            AppendI32Le(payload, caret->right);
            AppendI32Le(payload, caret->bottom);
            AppendU32Le(payload, caret->dpi);
            AppendU64Le(payload, caret->hwnd);
        } else if (const auto* focus = std::get_if<FocusLostRequest>(&request)) {
            msgType = MsgType::FocusLost;
            AppendU32Le(payload, focus->session_id);
        } else if (const auto* click = std::get_if<TakeClickRequest>(&request)) {
            msgType = MsgType::TakeClick;
            AppendU32Le(payload, click->session_id);
            AppendU64Le(payload, click->revision);
        } else if (const auto* ping = std::get_if<PingRequest>(&request)) {
            msgType = MsgType::Ping;
            AppendU32Le(payload, ping->seq);
        } else {
            return false;
        }

        return FinalizeFrame(msgType, payload, outFrame);
    } catch (...) {
        return false;
    }
}

std::optional<PipeRequest> DecodeRequest(std::span<const uint8_t> frame) noexcept {
    try {
        uint8_t rawType = 0;
        std::span<const uint8_t> payload;
        if (!SplitFrame(frame, rawType, payload)) {
            return std::nullopt;
        }

        Reader reader(payload);
        switch (static_cast<MsgType>(rawType)) {
            case MsgType::SessionActivate: {
                SessionActivateRequest req;
                if (!reader.ReadU32(req.session_id) ||
                    !reader.ReadU32(req.pid) ||
                    !reader.ReadString(req.process_name) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::SessionDeactivate: {
                SessionDeactivateRequest req;
                if (!reader.ReadU32(req.session_id) || !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::KeyEvent: {
                KeyEventRequest req;
                if (!reader.ReadU32(req.session_id) ||
                    !reader.ReadU16(req.vk) ||
                    !reader.ReadU16(req.scan_code) ||
                    !reader.ReadU32(req.unicode_char) ||
                    !reader.ReadU8(req.modifiers) ||
                    !reader.ReadBool(req.is_key_down) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::CaretUpdate: {
                CaretUpdateRequest req;
                if (!reader.ReadU32(req.session_id) ||
                    !reader.ReadI32(req.left) ||
                    !reader.ReadI32(req.top) ||
                    !reader.ReadI32(req.right) ||
                    !reader.ReadI32(req.bottom) ||
                    !reader.ReadU32(req.dpi) ||
                    !reader.ReadU64(req.hwnd) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::FocusLost: {
                FocusLostRequest req;
                if (!reader.ReadU32(req.session_id) || !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::TakeClick: {
                TakeClickRequest req;
                if (!reader.ReadU32(req.session_id) || !reader.ReadU64(req.revision) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            case MsgType::Ping: {
                PingRequest req;
                if (!reader.ReadU32(req.seq) || !reader.IsFinished()) {
                    return std::nullopt;
                }
                return req;
            }
            default:
                return std::nullopt;
        }
    } catch (...) {
        return std::nullopt;
    }
}

bool EncodeResponse(const PipeResponse& response, std::vector<uint8_t>& outFrame) noexcept {
    try {
        std::vector<uint8_t> payload;
        MsgType msgType = MsgType::Ack;

        if (std::holds_alternative<AckResponse>(response)) {
            msgType = MsgType::Ack;
        } else if (const auto* keyResp = std::get_if<KeyResponse>(&response)) {
            const uint8_t rawAction = static_cast<uint8_t>(keyResp->action);
            if (rawAction > static_cast<uint8_t>(KeyAction::ConsumedNoChange)) {
                return false;
            }
            msgType = MsgType::KeyResponse;
            AppendU8(payload, rawAction);
            if (!AppendString(payload, keyResp->text)) {
                return false;
            }
            AppendU16Le(payload, keyResp->cursor_pos);
            AppendU8(payload, keyResp->show_candidates ? 1u : 0u);
        } else if (const auto* pong = std::get_if<PongResponse>(&response)) {
            msgType = MsgType::Pong;
            AppendU32Le(payload, pong->seq);
        } else if (const auto* errResp = std::get_if<ErrorResponse>(&response)) {
            msgType = MsgType::Error;
            AppendU16Le(payload, errResp->code);
            if (!AppendString(payload, errResp->message)) {
                return false;
            }
        } else {
            return false;
        }

        return FinalizeFrame(msgType, payload, outFrame);
    } catch (...) {
        return false;
    }
}

std::optional<PipeResponse> DecodeResponse(std::span<const uint8_t> frame) noexcept {
    try {
        uint8_t rawType = 0;
        std::span<const uint8_t> payload;
        if (!SplitFrame(frame, rawType, payload)) {
            return std::nullopt;
        }

        Reader reader(payload);
        switch (static_cast<MsgType>(rawType)) {
            case MsgType::Ack: {
                if (!reader.IsFinished()) {
                    return std::nullopt;
                }
                return AckResponse{};
            }
            case MsgType::KeyResponse: {
                KeyResponse resp;
                uint8_t rawAction = 0;
                if (!reader.ReadU8(rawAction) ||
                    rawAction > static_cast<uint8_t>(KeyAction::ConsumedNoChange) ||
                    !reader.ReadString(resp.text) ||
                    !reader.ReadU16(resp.cursor_pos) ||
                    !reader.ReadBool(resp.show_candidates) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                resp.action = static_cast<KeyAction>(rawAction);
                return resp;
            }
            case MsgType::Pong: {
                PongResponse resp;
                if (!reader.ReadU32(resp.seq) || !reader.IsFinished()) {
                    return std::nullopt;
                }
                return resp;
            }
            case MsgType::Error: {
                ErrorResponse resp;
                if (!reader.ReadU16(resp.code) ||
                    !reader.ReadString(resp.message) ||
                    !reader.IsFinished()) {
                    return std::nullopt;
                }
                return resp;
            }
            default:
                return std::nullopt;
        }
    } catch (...) {
        return std::nullopt;
    }
}

uint32_t CurrentSessionId() noexcept {
    DWORD sessionId = 0;
    if (!::ProcessIdToSessionId(::GetCurrentProcessId(), &sessionId)) {
        return 0;
    }
    return static_cast<uint32_t>(sessionId);
}

std::wstring PipeNameForSession(uint32_t sessionId) noexcept {
    try {
        std::wstring result(kPipePrefix);
        result += std::to_wstring(sessionId);
        return result;
    } catch (...) {
        return {};
    }
}

std::wstring PipeNameForCurrentSession() noexcept {
    return PipeNameForSession(CurrentSessionId());
}

}  // namespace hallelujah::protocol
