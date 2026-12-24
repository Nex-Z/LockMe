#pragma once
#include <wincrypt.h>
#include <cwchar>

namespace lm {
constexpr auto Settings08 = L"SOFTWARE\\LockMe.Approval.08";
constexpr auto ReadyKey08 = L"SYSTEM\\CurrentControlSet\\Services\\LockMe.Boot\\Runtime";
constexpr auto Runtime08 = L"SYSTEM\\CurrentControlSet\\Services\\LockMe.Boot\\Runtime\\Current";

struct Key08 {
    HKEY h = nullptr;
    Key08() = default;
    Key08(const Key08&) = delete;
    Key08& operator=(const Key08&) = delete;
    ~Key08() { if (h) RegCloseKey(h); }
    bool open(PCWSTR path, HKEY root = HKEY_LOCAL_MACHINE, REGSAM rights = KEY_QUERY_VALUE) {
        return !h && !RegOpenKeyExW(root, path, 0, rights | KEY_WOW64_64KEY, &h);
    }
    bool read(PCWSTR name, DWORD kind, void* out, DWORD capacity, DWORD* actual = nullptr) const {
        DWORD type=0, size=capacity;
        if (!h || RegQueryValueExW(h, name, nullptr, &type, static_cast<BYTE*>(out), &size) ||
            type != kind || size == 0 || size > capacity) return false;
        if (actual) *actual = size;
        return actual || size == capacity;
    }
    bool set(PCWSTR name, DWORD number) const {
        return h && !RegSetValueExW(h, name, 0, REG_DWORD, reinterpret_cast<const BYTE*>(&number), sizeof(number));
    }
    bool number(PCWSTR name, DWORD& out) const { return read(name, REG_DWORD, &out, sizeof(out)); }
};

struct LiveNear08 {
    DWORD version, session;
    ULONGLONG measured, utc;
    BYTE id[16];
    bool valid(DWORD console, ULONGLONG tick, ULONGLONG filetime, const BYTE* expected) const {
        return version == 0x38304d4c && console && console != 0xffffffff && session == console &&
            measured && measured <= tick && tick - measured < 5000 &&
            utc && utc <= filetime && filetime - utc < 50000000ULL && !memcmp(id, expected, sizeof(id));
    }
};
static_assert(sizeof(LiveNear08) == 40);
inline ULONGLONG utcNow08() {
    FILETIME t{};
    GetSystemTimeAsFileTime(&t);
    return (static_cast<ULONGLONG>(t.dwHighDateTime) << 32) | t.dwLowDateTime;
}

// No token inspection or account lookup is needed to determine whether
// Windows has a user in any interactive session. Unknown always denies.
inline bool beforeLogin08() {
    const DWORD console = sessionId();
    if (!console || console != WTSGetActiveConsoleSessionId() || GetSystemMetrics(SM_REMOTESESSION) ||
        GetSystemMetrics(SM_REMOTECONTROL)) return false;
    PWTS_SESSION_INFOW list = nullptr;
    DWORD count = 0;
    if (!WTSEnumerateSessionsW(nullptr, 0, 1, &list, &count) || !list) return false;
    bool found = false, safe = count > 0 && count <= 128;
    for (DWORD i=0; i<count && safe; ++i) {
        const auto& s = list[i];
        if (!s.SessionId || s.State == WTSListen) continue;
        if (s.SessionId != console || found || s.State != WTSConnected) {
            safe = false; break;
        }
        LPWSTR value = nullptr;
        DWORD size = 0;
        if (!WTSQuerySessionInformationW(nullptr, console, WTSClientProtocolType, &value, &size)) {
            safe = false; break;
        }
        safe = value && size >= 2 && !*value;
        WTSFreeMemory(value);
        value = nullptr;
        if (!safe || !WTSQuerySessionInformationW(nullptr, console, WTSUserName, &value, &size)) {
            safe = false; break;
        }
        found = value && size >= 2 && !*value;
        WTSFreeMemory(value);
    }
    WTSFreeMemory(list);
    return safe && found;
}

struct Binding08 {
    BYTE id[16]{};
    WCHAR owner[192]{};
    DWORD kind = 0;
    bool read(const Key08& key, DWORD require = 1) {
        DWORD size = 0, state = 0;
        if (!key.number(L"State", state) || state != require ||
            !key.read(L"Id", REG_BINARY, id, sizeof(id)) || !key.number(L"Account", kind) ||
            (kind != 1 && kind != 2) ||
            !key.read(L"Owner", REG_SZ, owner, sizeof(owner), &size) || size % 2 ||
            size < 6 || owner[size / 2 - 1] || (wcslen(owner) + 1)*2 != size) return false;
        if (kind == 2) {
            Key08 options;
            DWORD hello = 0;
            if (!options.open(L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\PasswordLess\\Device") ||
                !options.number(L"DevicePasswordLessBuildVersion", hello) || hello) return false;
        }
        return !wcsncmp(owner, L"S-1-5-21-", 9);
    }
    bool matches(const Key08& key, DWORD state = 1) const {
        Binding08 other;
        return other.read(key, state) && !memcmp(other.id,id,sizeof(id)) &&
            other.kind == kind && !wcscmp(other.owner,owner);
    }
};

// Bind the approval to the Windows supplied principal, not to a label in
// application settings. Only the account selected by Windows can be packed.
inline bool sameAccount08(const Binding08& binding) {
    PSID sid = nullptr;
    if (!ConvertStringSidToSidW(binding.owner, &sid)) return false;
    WCHAR account[256]{}, domain[256]{}, machine[MAX_COMPUTERNAME_LENGTH+1]{};
    DWORD count = 256, space = 256, length = MAX_COMPUTERNAME_LENGTH + 1;
    SID_NAME_USE use{};
    bool ok = LookupAccountSidW(nullptr,sid,account,&count,domain,&space,&use) &&
        use == SidTypeUser && GetComputerNameW(machine, &length) && !_wcsicmp(domain,machine);
    LPBYTE data = nullptr;
    if (ok && !NetUserGetInfo(nullptr,account,23,&data) && data) {
        auto user = reinterpret_cast<USER_INFO_23*>(data);
        ok = EqualSid(sid,user->usri23_user_sid) && !(user->usri23_flags & (UF_ACCOUNTDISABLE|UF_LOCKOUT));
        NetApiBufferFree(data);
    } else ok = false;
    LocalFree(sid);
    data = nullptr;
    if (!ok || NetUserGetInfo(nullptr,account,24,&data) || !data) return false;
    struct InternetAccount { BOOL internet; DWORD flags; PWSTR provider; };
    auto info = reinterpret_cast<InternetAccount*>(data);
    ok = binding.kind == 2 ? info->internet && info->provider &&
        !_wcsicmp(info->provider,L"MicrosoftAccount") : !info->internet;
    NetApiBufferFree(data);
    return ok;
}

inline bool systemHost08() {
    HANDLE token = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) return false;
    alignas(TOKEN_USER) BYTE data[sizeof(TOKEN_USER)+SECURITY_MAX_SID_SIZE]{};
    DWORD length = 0;
    bool ok = GetTokenInformation(token, TokenUser, data, sizeof(data), &length) &&
        IsWellKnownSid(reinterpret_cast<TOKEN_USER*>(data)->User.Sid, WinLocalSystemSid);
    CloseHandle(token);
    return ok;
}

inline bool ticket08(const BYTE* expected, const Authorization& auth) {
    if (auth.characters != 32) return false;
    unsigned delta = 0;
    for (int i=0; i<32; ++i) delta |= (0x100u + expected[i]) ^ auth.input[i];
    return !delta;
}

struct Enrolled08 {
    Binding08 binding;
    LiveNear08 proof{};
    bool boot = false;
    bool used = false;
    bool live(bool consume = false) const {
        Key08 signal;
        LiveNear08 current{};
        if (!signal.open(Runtime08,HKEY_LOCAL_MACHINE,KEY_QUERY_VALUE | (consume ? KEY_SET_VALUE : 0)) ||
            !signal.read(L"LiveNear",REG_BINARY,&current,sizeof(current)) ||
            memcmp(&proof,&current,sizeof(current)) ||
            !current.valid(sessionId(),GetTickCount64(),utcNow08(),binding.id) || !beforeLogin08())
            return false;
        return !consume || !RegDeleteValueW(signal.h,L"LiveNear");
    }
    bool prepare(bool logon) {
        Key08 key;
        if (!systemHost08() || !key.open(Settings08) || !binding.read(key)) return false;
        if (lockedConsole()) {
            WCHAR owner[192]{};
            if (currentSid(owner)) return !wcscmp(owner, binding.owner);
        }
        DWORD enabled = 0;
        boot = logon && key.number(L"Boot", enabled) && enabled == 1 && beforeLogin08();
        return boot;
    }
    // The service waits for Windows to actually enumerate the bound account.
    // A ready notification conveys no authorization or presence information.
    bool receiveBoot(bool notify) {
        if (!boot) return false;
        if (notify) {
            Key08 runtime;
            LiveNear08 ready{0x52384D4C,sessionId(),GetTickCount64(),utcNow08(),{}};
            memcpy(ready.id,binding.id,sizeof(ready.id));
            if (!runtime.open(ReadyKey08,HKEY_LOCAL_MACHINE,KEY_SET_VALUE) ||
                RegSetValueExW(runtime.h,L"LoginReady",0,REG_BINARY,
                    reinterpret_cast<const BYTE*>(&ready),sizeof(ready))) return false;
        }
        Key08 signal;
        return signal.open(Runtime08) && signal.read(L"LiveNear",REG_BINARY,&proof,sizeof(proof)) && live();
    }
    bool pending(const Exchange& exchange) const {
        Key08 key;
        if (used || exchange.consumed || !key.open(Settings08) || !binding.matches(key)) return false;
        return boot ? live() : exchange.stillPending();
    }
    void result(bool ok) const {
        Key08 key;
        if (used && key.open(Settings08,HKEY_LOCAL_MACHINE,KEY_QUERY_VALUE | KEY_SET_VALUE) &&
            binding.matches(key,2)) {
            key.set(L"LastResult",ok ? 1 : 2);
            key.set(L"State",ok ? 1 : 3);
        }
    }

    // The opt-in registration stores exactly one Windows-protected local
    // credential. No clear or encrypted credential leaves this callback.
    // For unlock the desktop sent a random authorization ticket, never the
    // account password. For first sign-in a fresh service result is consumed.
    template<typename Submit> bool submit(Exchange& exchange, Submit packForWindows) {
        if (!pending(exchange) || !sameAccount08(binding) || !systemHost08()) return false;
        Key08 key, storage;
        if (!key.open(Settings08,HKEY_LOCAL_MACHINE,KEY_QUERY_VALUE | KEY_SET_VALUE) ||
            !binding.matches(key) || !storage.open(L"Private",key.h)) return false;
        Authorization approval{};
        if (!boot) {
            WCHAR current[192]{};
            if (!currentSid(current) || wcscmp(current,binding.owner) ||
                !exchange.keys.open(exchange.pending,approval)) {
                SecureZeroMemory(&approval,sizeof(approval)); return false;
            }
        }
        BYTE bytes[4096]{};
        DWORD length = 0;
        DATA_BLOB entropy{sizeof(binding.id),binding.id}, clear{};
        bool ok = storage.read(L"Protected",REG_BINARY,bytes,sizeof(bytes),&length);
        DATA_BLOB cipher{length,bytes};
        ok = ok && CryptUnprotectData(&cipher,nullptr,&entropy,nullptr,nullptr,CRYPTPROTECT_UI_FORBIDDEN,&clear) &&
            clear.pbData && clear.cbData >= 36 && clear.cbData <= 194 && !(clear.cbData % 2) &&
            (boot || (ticket08(clear.pbData,approval) && liveTicket(approval.sent)));
        SecureZeroMemory(&approval,sizeof(approval));
        SecureZeroMemory(bytes,sizeof(bytes));
        if (ok) {
            auto input = reinterpret_cast<PWSTR>(clear.pbData+32);
            const size_t count = (clear.cbData-32)/2;
            ok = !input[count-1] && wcslen(input)+1 == count && pending(exchange) &&
                (!boot || live(true)) && binding.matches(key) && key.set(L"State",2);
            if (ok) {
                used = true;
                key.set(L"LastKind",boot ? 1 : 2);
                key.set(L"LastResult",0);
                ok = (boot ? beforeLogin08() : exchange.stillPending()) && packForWindows(input);
                if (!ok) result(false);
            }
        }
        if (clear.pbData) {
            SecureZeroMemory(clear.pbData,clear.cbData);
            LocalFree(clear.pbData);
        }
        exchange.consumed = true;
        return ok;
    }
    static bool liveTicket(ULONGLONG stamp) { return lm::live(stamp,GetTickCount64()); }
};
} // namespace lm
