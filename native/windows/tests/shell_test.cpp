// 탐색기 확장의 순수 함수(이름 계산, 인용)를 검증합니다.
#include "../ShellExtension.cpp"
#include <iostream>

int main() {
    int failures = 0;
    auto check = [&](const wchar_t* input, const wchar_t* expected) {
        const std::wstring actual = archive_stem(input);
        if (actual != expected) {
            ++failures;
            std::wcerr << L"FAIL archive_stem(" << input << L") = " << actual << L", expected " << expected << L"\n";
        }
    };
    check(L"C:\\temp\\archive.zip", L"archive");
    check(L"/tmp/보고서.tar.gz", L"보고서");
    check(L"report.tar.bz2", L"report");
    check(L"data.tar.xz", L"data");
    check(L"data.tar.zst", L"data");
    check(L"PHOTO.JPG", L"PHOTO");
    check(L".tar.gz", L".tar");
    check(L"plain", L"plain");
    for (const bool shift : {false, true}) {
        if (std::wstring(action_flag(Action::Compress, shift)) != (shift ? L"--compress-options" : L"--compress")
            || std::wstring(action_flag(Action::ExtractHere, shift)) != L"--extract"
            || std::wstring(action_flag(Action::ExtractTo, shift)) != L"--extract-to") {
            ++failures;
            std::wcerr << L"FAIL command flags, shift=" << shift << L"\n";
        }
    }
    if (quote(L"C:\\a b") != L"\"C:\\a b\"") {
        ++failures;
        std::wcerr << L"FAIL quote simple path\n";
    }
    if (quote(L"a\"b") != L"\"a\\\"b\"") {
        ++failures;
        std::wcerr << L"FAIL quote embedded quote\n";
    }
    if (failures) {
        return 1;
    }
    std::wcout << L"DalZipShell tests passed\n";
    return 0;
}
