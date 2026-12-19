#pragma once

#include <windows.h>

namespace hallelujah::tsf {

// Freshly generated unique GUIDs for HallelujahIME-Win (NOT shared with PIME).
// {48148668-C148-465F-8FC7-B2155FC11465}
inline constexpr CLSID kClsidTextService = {
    0x48148668,
    0xC148,
    0x465F,
    {0x8F, 0xC7, 0xB2, 0x15, 0x5F, 0xC1, 0x14, 0x65},
};

// {E9BE87DC-EA16-4701-9FD0-316BD4B68538}
inline constexpr GUID kGuidProfile = {
    0xE9BE87DC,
    0xEA16,
    0x4701,
    {0x9F, 0xD0, 0x31, 0x6B, 0xD4, 0xB6, 0x85, 0x38},
};

inline constexpr wchar_t kClsidTextServiceString[] =
    L"{48148668-C148-465F-8FC7-B2155FC11465}";

inline constexpr wchar_t kServiceDescription[] = L"HallelujahIME-Win";
inline constexpr wchar_t kProfileDescription[] = L"Hallelujah English IME";
inline constexpr wchar_t kThreadingModel[] = L"Apartment";
inline constexpr LANGID kProfileLangId = MAKELANGID(LANG_ENGLISH, SUBLANG_ENGLISH_US);

} // namespace hallelujah::tsf
