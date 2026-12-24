// Opt-in V2 credential provider. The temporary build supports local unlock.
// The separately enrolled build also supports first sign-in at boot.
// Windows authenticates the selected account. Other providers remain available.
#define SECURITY_WIN32
#include <windows.h>
#include <credentialprovider.h>
#include <security.h>
#include <wincred.h>
#include <new>
#include "Exchange.h"
#ifdef LOCKME_SAVED
#include "Enrolled.h"
#endif

namespace lm {
#ifdef LOCKME_SAVED
constexpr GUID ProviderId{0xab70c413,0xe7d0,0x46f6,{0x88,0x98,0x95,0x04,0x1b,0x7f,0x26,0x41}};
#else
constexpr GUID ProviderId{0x9684bb21,0x4ebe,0x4e7b,{0xb4,0x1e,0x40,0xfc,0x37,0xe8,0x67,0x69}};
#endif
constexpr GUID ProviderIID{0xd27c3481,0x5a1c,0x45b2,{0x8a,0xaa,0xc2,0x0e,0xbb,0xe8,0x22,0x9e}};
constexpr GUID UserArrayIID{0x095c1484,0x1c0c,0x4388,{0x9c,0x6d,0x50,0x0e,0x61,0xbf,0x84,0xbd}};
constexpr GUID TileIID{0x63913a93,0x40c1,0x481a,{0x81,0x8d,0x40,0x72,0xff,0x8c,0x70,0xcc}};
constexpr GUID Tile2IID{0xfd672c54,0x40ea,0x4d6e,{0x9b,0x49,0xcf,0xb1,0xa7,0x50,0x7b,0xd7}};
constexpr PROPERTYKEY QualifiedName{{0xda520e51,0xf4e9,0x4739,{0xac,0x82,0x02,0xe0,0xa9,0x5c,0x90,0x30}},100};
LONG objects = 0;
struct Lifetime {
    LONG refs = 1;
    Lifetime(){ InterlockedIncrement(&objects); }
    ~Lifetime(){ InterlockedDecrement(&objects); }
};
#define LIFETIME \
    Lifetime life; \
    ULONG STDMETHODCALLTYPE AddRef() override { return InterlockedIncrement(&life.refs); } \
    ULONG STDMETHODCALLTYPE Release() override { ULONG n = InterlockedDecrement(&life.refs); if(!n) delete this; return n; }

HRESULT copyText(PCWSTR value, PWSTR* out) {
    if (!out) return E_POINTER;
    SIZE_T count = wcslen(value) + 1;
    *out = static_cast<PWSTR>(CoTaskMemAlloc(count * sizeof(WCHAR)));
    return *out ? StringCchCopyW(*out, count, value) : E_OUTOFMEMORY;
}
bool package(ULONG& id) {
    HANDLE connection = nullptr;
    if (LsaConnectUntrusted(&connection) != 0) return false;
    char name[] = "Negotiate";
    LSA_STRING value{9, 10, name};
    NTSTATUS result = LsaLookupAuthenticationPackage(connection, &value, &id);
    LsaDeregisterLogonProcess(connection);
    return result == 0;
}

// Never accept an account name from the application. Only pack credentials
// for the matching Windows-supplied user. Windows may refuse auto sign-in.
bool pack(PWSTR user, PWSTR input, CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION& out) {
    ULONG id = 0;
    if (!package(id)) return false;
    constexpr DWORD protect = 1, online = 8;
    DWORD flags = protect | (!_wcsnicmp(user, L"MicrosoftAccount\\", 17) ? online : 0);
    DWORD bytes = 0;
    if (CredPackAuthenticationBufferW(flags, user, input, nullptr, &bytes) ||
        GetLastError() != ERROR_INSUFFICIENT_BUFFER || !bytes || bytes > 65536) return false;
    BYTE* payload = static_cast<BYTE*>(CoTaskMemAlloc(bytes));
    if (!payload) return false;
    DWORD capacity = bytes;
    if (!CredPackAuthenticationBufferW(flags, user, input, payload, &bytes)) {
        SecureZeroMemory(payload, capacity);
        CoTaskMemFree(payload);
        return false;
    }
    out.ulAuthenticationPackage = id;
    out.clsidCredentialProvider = ProviderId;
    out.cbSerialization = bytes;
    out.rgbSerialization = payload;
    return true;
}

struct Tile final : ICredentialProviderCredential2 {
    Exchange link;
#ifdef LOCKME_SAVED
    Enrolled08 saved;
    bool pending() const { return saved.pending(link); }
#else
    bool pending() const { return link.stillPending(); }
#endif
    PWSTR name = nullptr;
    ~Tile() { CoTaskMemFree(name); }
    LIFETIME
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** result) override {
        if (!result) return E_POINTER;
        *result = nullptr;
        if (iid != IID_IUnknown && iid != TileIID && iid != Tile2IID) return E_NOINTERFACE;
        *result = static_cast<ICredentialProviderCredential2*>(this);
        AddRef();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetUserSid(PWSTR* value) override { return copyText(link.sid, value); }
    HRESULT STDMETHODCALLTYPE Advise(ICredentialProviderCredentialEvents*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE UnAdvise() override { return S_OK; }
    HRESULT STDMETHODCALLTYPE SetSelected(BOOL* automatic) override {
        *automatic = pending(); return S_OK;
    }
    HRESULT STDMETHODCALLTYPE SetDeselected() override { return S_OK; }
    HRESULT STDMETHODCALLTYPE GetFieldState(DWORD id, CREDENTIAL_PROVIDER_FIELD_STATE* display,
        CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE* editing) override {
        if (id != 0) return E_INVALIDARG;
        *display = CPFS_DISPLAY_IN_BOTH;
        *editing = CPFIS_NONE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetStringValue(DWORD id, PWSTR* out) override {
        return !id ? copyText(L"LockMe", out) : E_INVALIDARG;
    }
    HRESULT STDMETHODCALLTYPE GetCheckboxValue(DWORD, BOOL*, PWSTR*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetSubmitButtonValue(DWORD, DWORD*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetComboBoxValueCount(DWORD, DWORD*, DWORD*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetComboBoxValueAt(DWORD, DWORD, PWSTR*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetBitmapValue(DWORD, HBITMAP*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE SetStringValue(DWORD, PCWSTR) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE SetCheckboxValue(DWORD, BOOL) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE SetComboBoxSelectedValue(DWORD, DWORD) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE CommandLinkClicked(DWORD) override { return E_NOTIMPL; }

    HRESULT STDMETHODCALLTYPE GetSerialization(CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE* response,
        CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION* value, PWSTR* text,
        CREDENTIAL_PROVIDER_STATUS_ICON* icon) override {
        if (!response || !value) return E_POINTER;
        if (text) *text = nullptr;
        if (icon) *icon = CPSI_NONE;
        *response = CPGSR_NO_CREDENTIAL_NOT_FINISHED;
        *value = {};
#ifdef LOCKME_SAVED
        if (!name || !pending()) return S_OK;
        bool success = saved.submit(link,[&](PWSTR input){return pack(name,input,*value);});
        link.consumed = true;
#else
        WCHAR current[192]{};
        if (!name || !link.stillPending() || !currentSid(current) || wcscmp(current, link.sid)) return S_OK;
        link.consumed = true;
        Authorization approval{};
        bool success = link.keys.open(link.pending, approval) &&
            live(approval.sent, GetTickCount64()) && lockedConsole() && link.authorized() &&
            pack(name, approval.input, *value);
        SecureZeroMemory(&approval, sizeof(approval));
#endif
        link.status(success ? Submitted : Rejected);
        if (success) *response = CPGSR_RETURN_CREDENTIAL_FINISHED;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE ReportResult(NTSTATUS status, NTSTATUS substatus,
        PWSTR* text, CREDENTIAL_PROVIDER_STATUS_ICON* icon) override {
        if (text) *text = nullptr;
        if (icon) *icon = CPSI_NONE;
#ifdef LOCKME_SAVED
        (void)substatus; // Only the main status describes success.
        if (link.consumed) {
            link.status(!status ? Accepted : Rejected);
            saved.result(!status);
        }
#else
        if (link.consumed) link.status((!status && !substatus) ? Accepted : Rejected);
#endif
        return S_OK;
    }
};

struct Provider final : ICredentialProvider, ICredentialProviderSetUserArray {
    LIFETIME
    ICredentialProviderEvents* events = nullptr;
    ICredentialProviderUserArray* users = nullptr;
    Tile* tile = nullptr;
    HWND pump = nullptr;
    UINT_PTR context = 0;
    bool supported = false;
#ifdef LOCKME_SAVED
    bool bootAllowed = false;
#endif
    bool notified = false;
    bool invalidated = false;
    unsigned probes = 0;

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** result) override {
        if (!result) return E_POINTER;
        *result = nullptr;
        if (iid == IID_IUnknown || iid == ProviderIID) *result = static_cast<ICredentialProvider*>(this);
        else if (iid == UserArrayIID) *result = static_cast<ICredentialProviderSetUserArray*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ~Provider() {
        UnAdvise();
        if (users) users->Release();
        if (tile) tile->Release();
    }

    HRESULT STDMETHODCALLTYPE SetUsageScenario(CREDENTIAL_PROVIDER_USAGE_SCENARIO usage, DWORD) override {
        supported = usage == CPUS_LOGON || usage == CPUS_UNLOCK_WORKSTATION;
#ifdef LOCKME_SAVED
        bootAllowed = usage == CPUS_LOGON;
#endif
        return supported ? S_OK : E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE SetSerialization(const CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION*) override {
        return E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE SetUserArray(ICredentialProviderUserArray* list) override {
        if (list) list->AddRef();
        if (users) users->Release();
        users = list;
        return S_OK;
    }

    // Stay on the LogonUI apartment. No worker threads or cross-thread raw
    // COM pointers. A message-only control owns the timer for this advise.
    static void CALLBACK timer(HWND window, UINT, UINT_PTR, DWORD) {
        auto self = reinterpret_cast<Provider*>(GetWindowLongPtrW(window, GWLP_USERDATA));
        if (!self || window != self->pump) return;
        self->AddRef();
        self->poll();
        self->Release();
    }
    HRESULT STDMETHODCALLTYPE Advise(ICredentialProviderEvents* target, UINT_PTR token) override {
        UnAdvise();
        if (!target) return E_POINTER;
        events = target;
        events->AddRef();
        context = token;
        probes = 0;
        pump = CreateWindowExW(0, L"STATIC", nullptr, 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, nullptr, nullptr);
        if (!pump) { UnAdvise(); return E_FAIL; }
        SetWindowLongPtrW(pump, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(this));
        if (!SetTimer(pump, 1, 350, timer)) { UnAdvise(); return E_FAIL; }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE UnAdvise() override {
        if (pump) {
            KillTimer(pump, 1);
            SetWindowLongPtrW(pump, GWLP_USERDATA, 0);
            DestroyWindow(pump);
            pump = nullptr;
        }
        auto old = events;
        events = nullptr;
        if (old) old->Release();
        return S_OK;
    }

    Tile* findUser() {
        WCHAR current[192]{};
        DWORD count = 0;
#ifdef LOCKME_SAVED
        Enrolled08 saved;
        if (!users || !saved.prepare(bootAllowed) || FAILED(StringCchCopyW(current,192,saved.binding.owner)) ||
            FAILED(users->GetCount(&count)) || count > 256) return nullptr;
        Exchange probe;
        if (!saved.boot && (!probe.names(current) || !probe.authorized())) return nullptr;
#else
        if (!users || !currentSid(current) || FAILED(users->GetCount(&count)) || count > 256) return nullptr;
        Exchange probe;
        if (!probe.names(current) || !probe.authorized()) return nullptr;
#endif
        for (DWORD i = 0; i < count; ++i) {
            ICredentialProviderUser* u = nullptr;
            if (FAILED(users->GetAt(i, &u)) || !u) continue;
            PWSTR sid = nullptr;
            Tile* found = nullptr;
            if (SUCCEEDED(u->GetSid(&sid)) && sid && !_wcsicmp(current, sid)) {
#ifdef LOCKME_SAVED
                if (saved.boot && !saved.receiveBoot(probes % 3 == 1)) {
                    CoTaskMemFree(sid);
                    u->Release();
                    return nullptr;
                }
#endif
                found = new(std::nothrow) Tile;
#ifdef LOCKME_SAVED
                if (found) found->saved = saved;
                const bool needsExchange = !saved.boot;
#else
                const bool needsExchange = true;
#endif
                if (found && (!found->link.names(current) ||
                    FAILED(u->GetStringValue(QualifiedName, &found->name)) || !found->name || !*found->name ||
                    (needsExchange && !found->link.start()))) {
                    found->Release();
                    found = nullptr;
                }
            }
            CoTaskMemFree(sid);
            u->Release();
            if (found) return found;
        }
        return nullptr;
    }

    void poll() {
        if (!supported || !events || invalidated || !users) return;
        if (!tile) {
            // Opt-in predates locking. Do not poll the account database for
            // the rest of the day on machines with no active authorization.
#ifdef LOCKME_SAVED
            if (++probes > 210) { KillTimer(pump, 1); return; }
            tile = findUser();
#else
            if (++probes > 16) { KillTimer(pump, 1); return; }
            if (lockedConsole()) tile = findUser();
#endif
            if (!tile) return;
        }
        if (tile->link.consumed) { KillTimer(pump, 1); return; }
        if (!notified) {
#ifdef LOCKME_SAVED
            if (!tile->saved.boot && !tile->link.incoming()) return;
#else
            if (!tile->link.incoming()) return;
#endif
            if (!tile->pending()) return;
            notified = true;
        } else {
            if (tile->pending()) return;
            tile->link.status(Expired);
            invalidated = true;
        }
        auto target = events;
        target->AddRef();
        target->CredentialsChanged(context);
        target->Release();
    }

    HRESULT STDMETHODCALLTYPE GetFieldDescriptorCount(DWORD* count) override {
        if (!count) return E_POINTER;
        *count = 1;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetFieldDescriptorAt(DWORD index, CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (index != 0) return E_INVALIDARG;
        using D = CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR;
        auto field = static_cast<D*>(CoTaskMemAlloc(sizeof(D)));
        if (!field) return E_OUTOFMEMORY;
        *field = {};
        field->cpft = CPFT_LARGE_TEXT;
        HRESULT hr = copyText(L"LockMe", &field->pszLabel);
        if (FAILED(hr)) CoTaskMemFree(field); else *out = field;
        return hr;
    }
    HRESULT STDMETHODCALLTYPE GetCredentialCount(DWORD* count, DWORD* index, BOOL* automatic) override {
        if (!count || !index || !automatic) return E_POINTER;
        bool available = supported && notified && !invalidated && tile && tile->pending();
        *count = available ? 1 : 0;
        *index = available ? 0 : CREDENTIAL_PROVIDER_NO_DEFAULT;
        *automatic = available;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetCredentialAt(DWORD index, ICredentialProviderCredential** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (index || !supported || !notified || invalidated || !tile || !tile->pending()) return E_INVALIDARG;
        tile->AddRef();
        *value = tile;
        return S_OK;
    }
};

struct Factory final : IClassFactory {
    LIFETIME
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (iid != IID_IUnknown && iid != IID_IClassFactory) return E_NOINTERFACE;
        *value = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID iid, void** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        auto p = new(std::nothrow) Provider;
        if (!p) return E_OUTOFMEMORY;
        HRESULT hr = p->QueryInterface(iid, value);
        p->Release();
        return hr;
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override {
        if (lock) InterlockedIncrement(&objects); else InterlockedDecrement(&objects);
        return S_OK;
    }
};
} // namespace lm

extern "C" __declspec(dllexport) HRESULT WINAPI DllGetClassObject(REFCLSID id, REFIID iid, void** value) {
    if (!value) return E_POINTER;
    *value = nullptr;
    if (id != lm::ProviderId) return CLASS_E_CLASSNOTAVAILABLE;
    auto f = new(std::nothrow) lm::Factory;
    if (!f) return E_OUTOFMEMORY;
    HRESULT hr = f->QueryInterface(iid, value);
    f->Release();
    return hr;
}
extern "C" __declspec(dllexport) HRESULT WINAPI DllCanUnloadNow() {
    return InterlockedCompareExchange(&lm::objects, 0, 0) == 0 ? S_OK : S_FALSE;
}
