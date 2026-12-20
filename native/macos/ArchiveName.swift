import Foundation

// 앱의 archive_stem과 같은 규칙으로 "이름 압축 풀기" 폴더명을 만듭니다.
func dalzipArchiveStem(_ url: URL) -> String {
    let name = url.lastPathComponent
    let lower = name.lowercased()
    for suffix in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.hasSuffix(suffix) && name.count > suffix.count {
            return String(name.dropLast(suffix.count))
        }
    }
    let stem = url.deletingPathExtension().lastPathComponent
    return stem.isEmpty ? name : stem
}
