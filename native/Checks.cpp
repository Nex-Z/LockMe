// Standalone, unregistered test process. No LogonUI, IPC or sign-in calls.
#include <cstdio>
#include <initializer_list>
#include "Provider.cpp"

namespace {
unsigned checks = 0;
#define CHECK(test) do { ++checks; if (!(test)) { \
    std::fprintf(stderr, "FAIL: native check on line %d\n", __LINE__); return false; \
} } while (false)

bool noCredentials(ICredentialProvider* provider) {
    DWORD count = 1, index = 0;
    BOOL automatic = TRUE;
    CHECK(provider->GetCredentialCount(&count, &index, &automatic) == S_OK);
    CHECK(count == 0 && index == CREDENTIAL_PROVIDER_NO_DEFAULT && automatic == FALSE);
    ICredentialProviderCredential* tile = nullptr;
    CHECK(provider->GetCredentialAt(0, &tile) == E_INVALIDARG && !tile);
    return true;
}

bool factoryChecks() {
    CHECK(DllCanUnloadNow() == S_OK);
    void* value = nullptr;
    CHECK(DllGetClassObject(GUID_NULL, IID_IClassFactory, &value) == CLASS_E_CLASSNOTAVAILABLE && !value);
    CHECK(DllGetClassObject(lm::ProviderId, lm::TileIID, &value) == E_NOINTERFACE && !value);
    CHECK(DllCanUnloadNow() == S_OK);
    CHECK(DllGetClassObject(lm::ProviderId, IID_IClassFactory, &value) == S_OK && value);
    auto factory = static_cast<IClassFactory*>(value);
    CHECK(DllCanUnloadNow() == S_FALSE);
    CHECK(factory->QueryInterface(IID_IUnknown, &value) == S_OK && value == factory);
    static_cast<IUnknown*>(value)->Release();
    CHECK(factory->CreateInstance(factory, lm::ProviderIID, &value) == CLASS_E_NOAGGREGATION && !value);
    CHECK(factory->CreateInstance(nullptr, lm::TileIID, &value) == E_NOINTERFACE && !value);
    CHECK(factory->CreateInstance(nullptr, lm::ProviderIID, &value) == S_OK && value);
    auto provider = static_cast<ICredentialProvider*>(value);
    CHECK(factory->Release() == 0 && DllCanUnloadNow() == S_FALSE);
    CHECK(provider->QueryInterface(lm::UserArrayIID, &value) == S_OK && value);
    auto list = static_cast<ICredentialProviderSetUserArray*>(value);
    CHECK(list->QueryInterface(IID_IUnknown, &value) == S_OK && value == provider);
    static_cast<IUnknown*>(value)->Release();
    CHECK(list->SetUserArray(nullptr) == S_OK);
    list->Release();
    CHECK(provider->QueryInterface(lm::Tile2IID, &value) == E_NOINTERFACE && !value);
    CHECK(provider->Advise(nullptr, 0) == E_POINTER);
    CHECK(noCredentials(provider));
    const CREDENTIAL_PROVIDER_USAGE_SCENARIO scenarios[] = {
        CPUS_LOGON, CPUS_CREDUI, CPUS_UNLOCK_WORKSTATION, CPUS_CHANGE_PASSWORD, CPUS_PLAP, CPUS_INVALID
    };
    for (auto scenario : scenarios) {
        const bool supported = scenario == CPUS_LOGON || scenario == CPUS_UNLOCK_WORKSTATION;
        CHECK(provider->SetUsageScenario(scenario, 0) == (supported ? S_OK : E_NOTIMPL));
        CHECK(noCredentials(provider));
    }
    CHECK(provider->Release() == 0 && DllCanUnloadNow() == S_OK);

    auto tile = new(std::nothrow) lm::Tile;
    CHECK(tile && DllCanUnloadNow() == S_FALSE);
    CHECK(tile->QueryInterface(lm::Tile2IID, &value) == S_OK && value);
    auto v2 = static_cast<ICredentialProviderCredential2*>(value);
    CHECK(v2->QueryInterface(lm::TileIID, &value) == S_OK && value);
    auto v1 = static_cast<ICredentialProviderCredential*>(value);
    BOOL automatic = TRUE;
    CHECK(v1->SetSelected(&automatic) == S_OK && automatic == FALSE);
    v1->Release();
    v2->Release();
    CHECK(tile->Release() == 0 && DllCanUnloadNow() == S_OK && lm::objects == 0);
    return true;
}

bool memoryChecks() {
    // Synthetic time, session number and random, non-NUL BMP code units.
    // Keep every test value on this process's stack, unrelated to the user.
    lm::Authorization sample{};
    sample.sent = 123456;
    sample.session = 0x70123456;
    sample.characters = 32;
    CHECK(BCryptGenRandom(nullptr, reinterpret_cast<PUCHAR>(sample.input),
        sample.characters * sizeof(WCHAR), BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0);
    for (DWORD i = 0; i < sample.characters; ++i)
        sample.input[i] = static_cast<WCHAR>(0x1000 | (sample.input[i] & 0x0fff));

    lm::Offer offer{};
    lm::EphemeralKey receiver;
    CHECK(receiver.create(offer));
    CHECK(offer.status == lm::Ready && offer.used > 0 && offer.used <= sizeof(offer.key));
    BCRYPT_KEY_HANDLE sender = nullptr;
    CHECK(BCryptImportKeyPair(receiver.algorithm, nullptr, BCRYPT_RSAPUBLIC_BLOB, &sender,
        offer.key, offer.used, 0) == 0);
    lm::Request request{};
    request.sent = sample.sent;
    request.session = sample.session;
    BCRYPT_OAEP_PADDING_INFO padding{BCRYPT_SHA256_ALGORITHM, nullptr, 0};
    ULONG bytes = 0;
    const ULONG size = offsetof(lm::Authorization, input) + sample.characters * sizeof(WCHAR);
    auto status = BCryptEncrypt(sender, reinterpret_cast<PUCHAR>(&sample), size, &padding, nullptr, 0,
        request.sealed, sizeof(request.sealed), &bytes, BCRYPT_PAD_OAEP);
    CHECK(BCryptDestroyKey(sender) == 0);
    CHECK(status == 0 && bytes == sizeof(request.sealed));
    lm::Authorization received{};
    CHECK(receiver.open(request, received) && !memcmp(&sample, &received, size));
    CHECK(!receiver.key && !receiver.algorithm);
    SecureZeroMemory(&received, sizeof(received));
    CHECK(!receiver.open(request, received) && received.characters == 0);
    CHECK(lm::live(request.sent, request.sent));
    CHECK(lm::live(request.sent, request.sent + 4500));
    CHECK(!lm::live(request.sent, request.sent + 4501));
    CHECK(!lm::live(request.sent, request.sent - 1));
    CHECK(!lm::live(0, 0));
    return true;
}

bool formatChecks() {
    // Format only. No logon request, actual account name, password or network.
    WCHAR sample[] = L"MicrosoftAccount\\fixture@example.invalid";
    WCHAR local[] = L"LOCKME-TEST\\LocalFixture";
    WCHAR dummy[] = L"synthetic-test-only";
    for (auto name : {sample, local}) {
        CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION out{};
        CHECK(lm::pack(name, dummy, out));
        CHECK(out.clsidCredentialProvider == lm::ProviderId && out.cbSerialization > 0 && out.rgbSerialization);
        SecureZeroMemory(out.rgbSerialization, out.cbSerialization);
        CoTaskMemFree(out.rgbSerialization);
    }
    return true;
}

bool sessionMatch() {
    WCHAR sid[192]{};
    lm::Exchange probe;
    const bool matched = lm::currentSid(sid) && sid[0] != 0 && probe.names(sid) &&
        wcsstr(probe.marker, sid) && wcsstr(probe.offerName, sid) && wcsstr(probe.response, sid);
#ifdef LOCKME_SAVED
    lm::Binding08 binding;
    StringCchCopyW(binding.owner,192,sid);
    binding.kind = 2;
    bool msa = lm::sameAccount08(binding);
    binding.kind = 1;
    bool local = lm::sameAccount08(binding);
    std::printf("Enrolled provider read-only identity compatibility: MSA=%d, local=%d\n", msa,local);
    CHECK(!lm::beforeLogin08());
    CHECK(!lm::systemHost08());
    CHECK(msa != local);
    lm::LiveNear08 sample{0x38304d4c, 5, 100, 100000, {}};
    BYTE id[16]{};
    CHECK(sample.valid(5,5099,50099999,id));
    auto ready = sample;
    ready.version = 0x52384D4C;
    CHECK(!ready.valid(5,100,100000,id));
    CHECK(!sample.valid(5,5100,50099999,id));
    CHECK(!sample.valid(5,5099,50100000,id));
    CHECK(!sample.valid(5,99,100000,id));
    CHECK(!sample.valid(5,100,99999,id));
    CHECK(!sample.valid(4,100,100000,id));
    id[0] = 1;
    CHECK(!sample.valid(5,100,100000,id));
    BYTE token[32]{};
    lm::Authorization test{};
    test.characters = 32;
    for (unsigned i=0;i<32;++i) test.input[i] = 0x100 + (token[i] = static_cast<BYTE>(i));
    CHECK(lm::ticket08(token,test));
    token[1] ^= 1;
    CHECK(!lm::ticket08(token,test));
#endif
    SecureZeroMemory(sid, sizeof(sid));
    return matched;
}
} // namespace

int main() {
    if (!factoryChecks() || !memoryChecks() || !formatChecks()) return 1;
    const bool matched = sessionMatch();
    std::printf("PASS %u offline checks, no outstanding COM objects\n", checks);
    std::printf("Interactive session mapping (read only): %s\n", matched ? "matched" : "not confirmed");
    return matched ? 0 : 2;
}
