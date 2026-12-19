#pragma once

#include <windows.h>
#include "protocol.hpp"

namespace hallelujah::tsf {

constexpr bool IsLetterKey(UINT vk) noexcept {
    return vk >= 'A' && vk <= 'Z';
}

constexpr bool IsWordBoundary(UINT vk, std::uint8_t mods) noexcept {
    if (mods & (protocol::key_modifiers::kAlt | protocol::key_modifiers::kWin |
                protocol::key_modifiers::kCtrl)) {
        return false;
    }
    return vk == VK_SPACE || vk == VK_RETURN || vk == VK_TAB || vk == VK_ESCAPE ||
           (vk >= VK_END && vk <= VK_DOWN) || (vk >= '0' && vk <= '9') ||
           (vk >= VK_OEM_1 && vk <= VK_OEM_3) || (vk >= VK_OEM_4 && vk <= VK_OEM_7);
}

constexpr bool IsCancelChord(UINT vk, std::uint8_t mods) noexcept {
    using namespace protocol::key_modifiers;
    return (mods & (kCtrl | kShift | kAlt | kWin)) == kCtrl &&
           (vk == VK_BACK || vk == 'Z');
}

// Request an actual OnKeyDown callback to finish the composition before
// returning the shortcut to the host. Never act on a modifier key by itself.
constexpr bool FinishBeforeHostKey(UINT vk, std::uint8_t mods) noexcept {
    using namespace protocol::key_modifiers;
    if (mods & (kAlt | kWin)) {
        return vk == VK_TAB;
    }
    if (mods & kCtrl) {
        return !IsCancelChord(vk, mods) && (IsLetterKey(vk) || vk == VK_DELETE ||
            vk == VK_BACK || (vk >= VK_PRIOR && vk <= VK_DOWN));
    }
    return vk == VK_HOME || vk == VK_END || vk == VK_DELETE || vk == VK_TAB ||
           ((mods & kShift) && vk >= VK_PRIOR && vk <= VK_DOWN);
}

} // namespace hallelujah::tsf
