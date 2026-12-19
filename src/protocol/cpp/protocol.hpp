#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <variant>
#include <vector>

namespace hallelujah::protocol {

// Protocol v1 (Little-Endian) wire constants.
// Frame layout: [u32 payload_len (max 65536)][u8 version=1][u8 msg_type][payload...]
// Here payload_len is the exact byte length of [payload...] (excluding the 6-byte header).
// Strings inside payload are encoded as [u16 byte_len (LE)][UTF-8 bytes].
inline constexpr uint8_t kProtocolVersion = 1;
inline constexpr size_t kFrameHeaderSize = 6;
inline constexpr size_t kMaxFramePayload = 65536;
inline constexpr size_t kMaxStringBytes = 65535;
inline constexpr uint32_t kDefaultTimeoutMs = 20;
inline constexpr wchar_t kPipePrefix[] = L"\\\\.\\pipe\\HallelujahIME-Win-";

enum class MsgType : uint8_t {
    SessionActivate = 0x01,
    SessionDeactivate = 0x02,
    KeyEvent = 0x03,
    CaretUpdate = 0x04,
    FocusLost = 0x05,
    Ping = 0x06,
    TakeClick = 0x07,

    Ack = 0x81,
    KeyResponse = 0x82,
    Pong = 0x83,
    Error = 0xFF,
};

namespace key_modifiers {
inline constexpr uint8_t kNone = 0;
inline constexpr uint8_t kShift = 1u << 0;
inline constexpr uint8_t kCtrl = 1u << 1;
inline constexpr uint8_t kAlt = 1u << 2;
inline constexpr uint8_t kCaps = 1u << 3;
inline constexpr uint8_t kWin = 1u << 4;
inline constexpr uint8_t kAllKnown = 0x1Fu;
}  // namespace key_modifiers

enum class KeyAction : uint8_t {
    PassThrough = 0,
    UpdateComposition = 1,
    Commit = 2,
    Clear = 3,
    ConsumedNoChange = 4,
};

struct CaretRect {
    int32_t left = 0;
    int32_t top = 0;
    int32_t right = 0;
    int32_t bottom = 0;
    uint32_t dpi = 96;
};

// Request payloads (TSF -> Server)
struct SessionActivateRequest {
    uint32_t session_id = 0;
    uint32_t pid = 0;
    std::string process_name;
};

struct SessionDeactivateRequest {
    uint32_t session_id = 0;
};

struct KeyEventRequest {
    uint32_t session_id = 0;
    uint16_t vk = 0;
    uint16_t scan_code = 0;
    uint32_t unicode_char = 0;
    uint8_t modifiers = 0;
    bool is_key_down = false;
};

struct CaretUpdateRequest {
    uint32_t session_id = 0;
    int32_t left = 0;
    int32_t top = 0;
    int32_t right = 0;
    int32_t bottom = 0;
    uint32_t dpi = 96;
    uint64_t hwnd = 0;
};

struct FocusLostRequest {
    uint32_t session_id = 0;
};

struct PingRequest {
    uint32_t seq = 0;
};

struct TakeClickRequest {
    uint32_t session_id = 0;
    uint64_t revision = 0;
};

using PipeRequest = std::variant<
    SessionActivateRequest,
    SessionDeactivateRequest,
    KeyEventRequest,
    CaretUpdateRequest,
    FocusLostRequest,
    PingRequest,
    TakeClickRequest>;

// Response payloads (Server -> TSF)
struct AckResponse {};

struct KeyResponse {
    KeyAction action = KeyAction::PassThrough;
    std::string text;
    uint16_t cursor_pos = 0;
    bool show_candidates = false;
};

struct PongResponse {
    uint32_t seq = 0;
};

struct ErrorResponse {
    uint16_t code = 0;
    std::string message;
};

using PipeResponse = std::variant<
    AckResponse,
    KeyResponse,
    PongResponse,
    ErrorResponse>;

// Exception-free encoding and decoding API (no exceptions cross this boundary).
bool DecodeHeader(
    std::span<const uint8_t> header,
    uint32_t& outPayloadLen,
    uint8_t& outVersion,
    uint8_t& outMsgType) noexcept;

bool EncodeRequest(const PipeRequest& request, std::vector<uint8_t>& outFrame) noexcept;
std::optional<PipeRequest> DecodeRequest(std::span<const uint8_t> frame) noexcept;

bool EncodeResponse(const PipeResponse& response, std::vector<uint8_t>& outFrame) noexcept;
std::optional<PipeResponse> DecodeResponse(std::span<const uint8_t> frame) noexcept;

// Windows session helpers.
uint32_t CurrentSessionId() noexcept;
std::wstring PipeNameForSession(uint32_t sessionId) noexcept;
std::wstring PipeNameForCurrentSession() noexcept;

}  // namespace hallelujah::protocol
