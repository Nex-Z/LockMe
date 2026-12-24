#pragma once
#include <windows.h>
#include <sddl.h>
#include <aclapi.h>
#include <bcrypt.h>
#include <wtsapi32.h>
#include <lm.h>
#include <strsafe.h>

namespace lm {
// Session-local, one-way, read-only views. Each end must own its own object.
// No commands are accepted remotely and no password is stored in a view.
struct Mapping {
    HANDLE handle = nullptr;
    void* bytes = nullptr;
    Mapping() = default;
    Mapping(const Mapping&) = delete;
    Mapping& operator=(const Mapping&) = delete;
    void reset() {
        if (bytes) UnmapViewOfFile(bytes);
        if (handle) CloseHandle(handle);
        bytes = nullptr; handle = nullptr;
    }
    ~Mapping() { reset(); }

    bool read(PCWSTR name, PCWSTR owner, SIZE_T length) {
        reset();
        handle = OpenFileMappingW(FILE_MAP_READ | READ_CONTROL, FALSE, name);
        if (!handle) return false;
        PSID actual = nullptr, expected = nullptr;
        PSECURITY_DESCRIPTOR descriptor = nullptr;
        bool valid = GetSecurityInfo(handle, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION,
            &actual, nullptr, nullptr, nullptr, &descriptor) == ERROR_SUCCESS && actual &&
            ConvertStringSidToSidW(owner, &expected) && EqualSid(expected, actual);
        LocalFree(descriptor); LocalFree(expected);
        if (valid) bytes = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, length);
        return bytes != nullptr;
    }

    bool publish(PCWSTR name, PCWSTR sid, DWORD length) {
        WCHAR acl[320] = {};
        PSECURITY_DESCRIPTOR sd = nullptr;
        if (FAILED(StringCchPrintfW(acl, 320, L"O:SYD:P(A;;GA;;;SY)(A;;GR;;;%s)", sid)) ||
            !ConvertStringSecurityDescriptorToSecurityDescriptorW(acl, SDDL_REVISION_1, &sd, nullptr)) return false;
        SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
        handle = CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, length, name);
        bool created = handle && GetLastError() != ERROR_ALREADY_EXISTS;
        LocalFree(sd);
        if (created) bytes = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, length);
        if (!bytes) reset();
        return bytes != nullptr;
    }
};

inline DWORD sessionId() {
    DWORD id;
    return ProcessIdToSessionId(GetCurrentProcessId(), &id) ? id : 0;
}

inline bool lockedConsole() {
    DWORD id = sessionId();
    if (!id || id != WTSGetActiveConsoleSessionId() || GetSystemMetrics(SM_REMOTESESSION)
        || GetSystemMetrics(SM_REMOTECONTROL)) return false;
    LPWSTR data = nullptr;
    DWORD bytes = 0;
    if (!WTSQuerySessionInformationW(nullptr, id, WTSClientProtocolType, &data, &bytes)) return false;
    bool local = bytes >= 2 && data && *data == 0;
    WTSFreeMemory(data);
    if (!local || !WTSQuerySessionInformationW(nullptr, id, static_cast<WTS_INFO_CLASS>(25), &data, &bytes)) return false;
    // WTSINFOEXW level 1, native x64 prefix.
    const auto p = reinterpret_cast<const DWORD*>(data);
    bool ok = p && bytes >= 20 && p[0] == 1 && p[2] == id && p[3] == WTSActive && p[4] == 0;
    WTSFreeMemory(data);
    return ok;
}

// Accept only the local SAM principal for the active console, including a
// personal Microsoft account linked to that principal. Never select user zero.
inline bool currentSid(WCHAR (&sid)[192]) {
    LPWSTR name = nullptr, authority = nullptr;
    DWORD len = 0, size = MAX_COMPUTERNAME_LENGTH + 1;
    WCHAR host[MAX_COMPUTERNAME_LENGTH + 1] = {};
    if (!GetComputerNameW(host, &size) ||
        !WTSQuerySessionInformationW(nullptr, sessionId(), WTSDomainName, &authority, &len)) return false;
    bool local = authority && !_wcsicmp(authority, host);
    WTSFreeMemory(authority);
    if (!local || !WTSQuerySessionInformationW(nullptr, sessionId(), WTSUserName, &name, &len)) return false;
    LPBYTE info = nullptr;
    bool ok = name && *name && NetUserGetInfo(nullptr, name, 23, &info) == NERR_Success;
    WTSFreeMemory(name);
    if (!ok || !info) return false;
    auto account = reinterpret_cast<USER_INFO_23*>(info);
    LPWSTR text = nullptr;
    ok = !(account->usri23_flags & (UF_ACCOUNTDISABLE | UF_LOCKOUT)) &&
        ConvertSidToStringSidW(account->usri23_user_sid, &text) && SUCCEEDED(StringCchCopyW(sid, 192, text));
    LocalFree(text); NetApiBufferFree(info);
    return ok;
}

inline bool live(ULONGLONG tick, ULONGLONG now) { return tick > 0 && now >= tick && now - tick <= 4500; }
struct Offer { volatile LONG status; ULONG used; BYTE key[320]; };
struct Request { DWORD ready; DWORD session; ULONGLONG sent; BYTE sealed[256]; };
struct Authorization { ULONGLONG sent; DWORD session; DWORD characters; WCHAR input[81]; };
static_assert(sizeof(Offer) == 328 && sizeof(Request) == 272 && sizeof(Authorization) <= 190);
enum Progress { Ready = 1, Received, Submitted, Accepted, Rejected, Expired };

struct EphemeralKey {
    BCRYPT_ALG_HANDLE algorithm = nullptr;
    BCRYPT_KEY_HANDLE key = nullptr;
    ~EphemeralKey() { reset(); }
    void reset() {
        if (key) BCryptDestroyKey(key);
        if (algorithm) BCryptCloseAlgorithmProvider(algorithm, 0);
        key = nullptr; algorithm = nullptr;
    }
    bool create(Offer& offer) {
        reset();
        if (BCryptOpenAlgorithmProvider(&algorithm, BCRYPT_RSA_ALGORITHM, nullptr, 0) < 0 ||
            BCryptGenerateKeyPair(algorithm, &key, 2048, 0) < 0 || BCryptFinalizeKeyPair(key, 0) < 0 ||
            BCryptExportKey(key, nullptr, BCRYPT_RSAPUBLIC_BLOB, offer.key, sizeof(offer.key), &offer.used, 0) < 0)
            return false;
        InterlockedExchange(&offer.status, Ready);
        return true;
    }

    bool open(Request& request, Authorization& auth) {
        ULONG used = 0;
        BCRYPT_OAEP_PADDING_INFO padding{BCRYPT_SHA256_ALGORITHM, nullptr, 0};
        BYTE buffer[256] = {};
        auto status = key ? BCryptDecrypt(key, request.sealed, sizeof(request.sealed), &padding, nullptr, 0,
            buffer, sizeof(buffer), &used, BCRYPT_PAD_OAEP) : -1;
        reset(); // even a malformed attempt consumes this key
        if (status == 0 && used >= 18 && used <= sizeof(auth)) memcpy(&auth, buffer, used);
        SecureZeroMemory(buffer, sizeof(buffer));
        return status == 0 && auth.session == request.session && auth.sent == request.sent &&
            auth.characters > 0 && auth.characters <= 80 && used == 16 + auth.characters * 2 &&
            auth.input[auth.characters] == 0 && wcslen(auth.input) == auth.characters;
    }
};

struct Exchange {
    WCHAR sid[192]{}, marker[240]{}, response[240]{}, offerName[240]{};
    Mapping publisher;
    EphemeralKey keys;
    Request pending{};
    Offer* offer = nullptr;
    bool consumed = false;
    bool names(PCWSTR own) {
#ifdef LOCKME_SAVED
        return SUCCEEDED(StringCchCopyW(sid, 192, own)) &&
            SUCCEEDED(StringCchPrintfW(marker, 240, L"Local\\LockMe.V08.%s.Armed", sid)) &&
            SUCCEEDED(StringCchPrintfW(response, 240, L"Local\\LockMe.V08.%s.Request", sid)) &&
            SUCCEEDED(StringCchPrintfW(offerName, 240, L"Local\\LockMe.V08.%s.Offer", sid));
#else
        return SUCCEEDED(StringCchCopyW(sid, 192, own)) &&
            SUCCEEDED(StringCchPrintfW(marker, 240, L"Local\\LockMe.V06.%s.Armed", sid)) &&
            SUCCEEDED(StringCchPrintfW(response, 240, L"Local\\LockMe.V06.%s.Request", sid)) &&
            SUCCEEDED(StringCchPrintfW(offerName, 240, L"Local\\LockMe.V06.%s.Offer", sid));
#endif
    }
    bool authorized() const {
        Mapping intent;
        return intent.read(marker, sid, 4) && *static_cast<const DWORD*>(intent.bytes) == sessionId();
    }
    void status(Progress value) {
        if (offer) InterlockedExchange(&offer->status, value);
    }
    bool start() {
        if (offer || !authorized() || !publisher.publish(offerName, sid, sizeof(Offer))) return false;
        offer = static_cast<Offer*>(publisher.bytes);
        if (keys.create(*offer)) return true;
        status(Rejected);
        consumed = true;
        return false;
    }
    bool incoming() {
        if (!offer || offer->status != Ready || consumed) return false;
        Mapping message;
        if (!message.read(response, sid, sizeof(Request))) return false;
        memcpy(&pending, message.bytes, sizeof(pending));
        if (pending.ready != 1 || pending.session != sessionId() || !live(pending.sent, GetTickCount64()))
            return false;
        status(Received);
        return true;
    }
    bool stillPending() const {
        if (consumed || !offer || offer->status != Received || !live(pending.sent, GetTickCount64())) return false;
        Mapping message;
        return message.read(response, sid, sizeof(Request)) &&
            !memcmp(message.bytes, &pending, sizeof(pending)) && authorized() && lockedConsole();
    }
};
} // namespace lm
