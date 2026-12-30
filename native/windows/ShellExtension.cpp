#include <windows.h>
#include <shobjidl.h>
#include <shlwapi.h>
#include <atomic>
#include <cwchar>
#include <cwctype>
#include <filesystem>
#include <string>
#include <vector>
#include <algorithm>

// 선택된 파일 배열을 받아 메뉴 제목을 동적으로 구성합니다.
static const CLSID CLSID_DalZip = {0x627ed496,0x2f22,0x459e,{0xa0,0xec,0xd2,0x45,0x9e,0x46,0xc1,0x91}};
static const CLSID CLSID_DalZipExtract = {0x627ed496,0x2f22,0x459e,{0xa0,0xec,0xd2,0x45,0x9e,0x46,0xc1,0x92}};
static const CLSID CLSID_DalZipExtractTo = {0x627ed496,0x2f22,0x459e,{0xa0,0xec,0xd2,0x45,0x9e,0x46,0xc1,0x93}};
static std::atomic<long> objects{0};
enum class Action { Compress, ExtractHere, ExtractTo };
static const wchar_t* action_flag(Action action, bool shift) {
    if (action == Action::ExtractHere) return L"--extract";
    if (action == Action::ExtractTo) return L"--extract-to";
    return shift ? L"--compress-options" : L"--compress";
}
static std::wstring executable() {
    wchar_t buffer[32768]; DWORD bytes = sizeof(buffer);
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\DalZip", L"Executable", RRF_RT_REG_SZ, nullptr, buffer, &bytes) != ERROR_SUCCESS) return {};
    return buffer;
}
static HRESULT paths(IShellItemArray* items, std::vector<std::wstring>& result) {
    if (!items) return E_INVALIDARG;
    DWORD count = 0; HRESULT hr = items->GetCount(&count); if (FAILED(hr)) return hr;
    for (DWORD i = 0; i < count; ++i) {
        IShellItem* item = nullptr; hr = items->GetItemAt(i, &item); if (FAILED(hr)) return hr;
        PWSTR path = nullptr; hr = item->GetDisplayName(SIGDN_FILESYSPATH, &path); item->Release();
        if (FAILED(hr)) return hr; result.emplace_back(path); CoTaskMemFree(path);
    }
    return result.empty() ? E_INVALIDARG : S_OK;
}
static bool archives(const std::vector<std::wstring>& selected) {
    const std::vector<std::wstring> formats = {L".zip", L".zipx", L".7z", L".rar", L".tar", L".gz", L".tgz", L".bz2", L".tbz2", L".xz", L".txz", L".zst"};
    return !selected.empty() && std::all_of(selected.begin(), selected.end(), [&](const auto& path) {
        auto attributes = GetFileAttributesW(path.c_str());
        auto extension = std::filesystem::path(path).extension().wstring();
        std::transform(extension.begin(), extension.end(), extension.begin(), towlower);
        return attributes != INVALID_FILE_ATTRIBUTES && !(attributes & FILE_ATTRIBUTE_DIRECTORY) && std::find(formats.begin(), formats.end(), extension) != formats.end();
    });
}
// 앱의 archive_stem과 같은 규칙으로 "이름 압축 풀기" 폴더명을 만듭니다.
static std::wstring archive_stem(const std::wstring& path) {
    const std::filesystem::path file(path);
    const std::wstring name = file.filename().wstring();
    for (const wchar_t* suffix : {L".tar.gz", L".tar.bz2", L".tar.xz", L".tar.zst"}) {
        const size_t length = std::wcslen(suffix);
        if (name.size() > length) {
            std::wstring tail = name.substr(name.size() - length);
            std::transform(tail.begin(), tail.end(), tail.begin(), towlower);
            if (tail == suffix) return name.substr(0, name.size() - length);
        }
    }
    std::wstring stem = file.stem().wstring();
    return stem.empty() ? name : stem;
}
// Windows 명령행 인자 규칙에 따라 따옴표와 마지막 역슬래시를 이스케이프합니다.
static std::wstring quote(const std::wstring& value) {
    std::wstring out = L"\""; size_t slashes = 0;
    for (wchar_t c : value) {
        if (c == L'\\') { ++slashes; continue; }
        if (c == L'"') { out.append(slashes * 2 + 1, L'\\'); out += c; }
        else { out.append(slashes, L'\\'); out += c; }
        slashes = 0;
    }
    out.append(slashes * 2, L'\\'); out += L'"'; return out;
}
class Command final : public IExplorerCommand {
    std::atomic<ULONG> references{1};
    Action action;
public:
    explicit Command(Action mode) : action(mode) { ++objects; } ~Command() { --objects; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** out) override {
        if (!out) return E_POINTER; *out = nullptr;
        if (id == IID_IUnknown || id == IID_IExplorerCommand) { *out = static_cast<IExplorerCommand*>(this); AddRef(); return S_OK; } return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++references; }
    ULONG STDMETHODCALLTYPE Release() override { ULONG n = --references; if (!n) delete this; return n; }
    HRESULT STDMETHODCALLTYPE GetTitle(IShellItemArray* items, LPWSTR* title) override {
        if (action == Action::ExtractHere) return SHStrDupW(L"현재 폴더에 압축 풀기", title);
        std::vector<std::wstring> selected; HRESULT hr = paths(items, selected);
        if (FAILED(hr)) return SHStrDupW(action == Action::ExtractTo ? L"압축 풀기" : L"DalZip으로 압축하기", title);
        if (action == Action::ExtractTo) return SHStrDupW((archive_stem(selected.front()) + L" 압축 풀기").c_str(), title);
        std::filesystem::path first(selected.front());
        const auto attributes = GetFileAttributesW(selected.front().c_str());
        auto name = (attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY)) ? first.filename().wstring() : first.stem().wstring();
        return SHStrDupW((name + L".zip으로 압축하기").c_str(), title);
    }
    HRESULT STDMETHODCALLTYPE GetIcon(IShellItemArray*, LPWSTR* icon) override { return SHStrDupW((executable() + L",0").c_str(), icon); }
    HRESULT STDMETHODCALLTYPE GetToolTip(IShellItemArray*, LPWSTR* text) override {
        const wchar_t* tip = action == Action::ExtractHere ? L"압축 파일을 현재 폴더에 바로 풉니다"
            : action == Action::ExtractTo ? L"압축 파일 이름의 새 폴더에 풉니다"
            : L"바로 ZIP으로 압축합니다. Shift를 누른 채 선택하면 압축 옵션이 열립니다.";
        return SHStrDupW(tip, text);
    }
    HRESULT STDMETHODCALLTYPE GetCanonicalName(GUID* id) override {
        if (!id) return E_POINTER;
        *id = action == Action::ExtractHere ? CLSID_DalZipExtract : action == Action::ExtractTo ? CLSID_DalZipExtractTo : CLSID_DalZip;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetState(IShellItemArray* items, BOOL, EXPCMDSTATE* state) override {
        if (!state) return E_POINTER;
        std::vector<std::wstring> selected;
        *state = SUCCEEDED(paths(items, selected)) && (action == Action::Compress || archives(selected)) ? ECS_ENABLED : ECS_HIDDEN;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Invoke(IShellItemArray* items, IBindCtx*) override {
        std::vector<std::wstring> selected; HRESULT hr = paths(items, selected); if (FAILED(hr)) return hr;
        if (action != Action::Compress && !archives(selected)) return E_INVALIDARG;
        auto exe = executable(); if (exe.empty()) return HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND);
        const bool shift = (GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0;
        std::wstring line = quote(exe) + L" " + action_flag(action, shift);
        for (const auto& path : selected) line += L" " + quote(path);
        if (line.size() >= 32767) return HRESULT_FROM_WIN32(ERROR_FILENAME_EXCED_RANGE);
        STARTUPINFOW startup{}; startup.cb = sizeof(startup); PROCESS_INFORMATION process{};
        if (!CreateProcessW(exe.c_str(), line.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &startup, &process)) return HRESULT_FROM_WIN32(GetLastError());
        CloseHandle(process.hThread); CloseHandle(process.hProcess); return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetFlags(EXPCMDFLAGS* flags) override { if (!flags) return E_POINTER; *flags = ECF_DEFAULT; return S_OK; }
    HRESULT STDMETHODCALLTYPE EnumSubCommands(IEnumExplorerCommand** commands) override { if (commands) *commands = nullptr; return E_NOTIMPL; }
};
class Factory final : public IClassFactory {
    std::atomic<ULONG> references{1};
    Action action;
public:
    explicit Factory(Action mode) : action(mode) { ++objects; } ~Factory() { --objects; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** out) override { if (!out) return E_POINTER; *out = nullptr; if (id == IID_IUnknown || id == IID_IClassFactory) { *out = static_cast<IClassFactory*>(this); AddRef(); return S_OK; } return E_NOINTERFACE; }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++references; }
    ULONG STDMETHODCALLTYPE Release() override { ULONG n = --references; if (!n) delete this; return n; }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID id, void** out) override { if (outer) return CLASS_E_NOAGGREGATION; auto* command = new(std::nothrow) Command(action); if (!command) return E_OUTOFMEMORY; HRESULT hr = command->QueryInterface(id, out); command->Release(); return hr; }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override { objects += lock ? 1 : -1; return S_OK; }
};
extern "C" HRESULT __stdcall DllGetClassObject(REFCLSID clsid, REFIID id, void** out) {
    Action action;
    if (clsid == CLSID_DalZip) action = Action::Compress;
    else if (clsid == CLSID_DalZipExtract) action = Action::ExtractHere;
    else if (clsid == CLSID_DalZipExtractTo) action = Action::ExtractTo;
    else return CLASS_E_CLASSNOTAVAILABLE;
    auto* factory = new(std::nothrow) Factory(action);
    if (!factory) return E_OUTOFMEMORY;
    HRESULT hr = factory->QueryInterface(id, out); factory->Release(); return hr;
}
extern "C" HRESULT __stdcall DllCanUnloadNow() { return objects == 0 ? S_OK : S_FALSE; }
