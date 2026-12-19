import Cocoa
import FinderSync

@objc(DalZipFinderSync)
final class DalZipFinderSync: FIFinderSync {
    override init() {
        super.init()
        FIFinderSyncController.default().directoryURLs = [URL(fileURLWithPath: "/")]
    }

    override func menu(for menuKind: FIMenuKind) -> NSMenu? {
        guard menuKind == .contextualMenuForItems,
              let selected = FIFinderSyncController.default().selectedItemURLs(),
              let first = selected.first else { return nil }
        let directory = (try? first.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
        let representative = directory ? first.lastPathComponent : first.deletingPathExtension().lastPathComponent
        let menu = NSMenu()
        let item = NSMenuItem(title: "\(representative).zip으로 압축하기", action: #selector(compress(_:)), keyEquivalent: "")
        item.target = self
        item.image = NSImage(systemSymbolName: "archivebox", accessibilityDescription: "DalZip 압축")
        menu.addItem(item)
        let formats: Set<String> = ["zip", "zipx", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst"]
        if selected.allSatisfy({ formats.contains($0.pathExtension.lowercased()) && (try? $0.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) != true }) {
            let hereItem = NSMenuItem(title: "현재 폴더에 압축 풀기", action: #selector(extractHere(_:)), keyEquivalent: "")
            hereItem.image = NSImage(systemSymbolName: "arrow.down.doc", accessibilityDescription: "현재 폴더에 압축 풀기")
            menu.addItem(hereItem)
            let extractItem = NSMenuItem(title: "\(archiveStem(first)) 압축 풀기", action: #selector(extractTo(_:)), keyEquivalent: "")
            extractItem.image = NSImage(systemSymbolName: "folder", accessibilityDescription: "압축 풀기")
            menu.addItem(extractItem)
        }
        return menu
    }

    // 앱의 archive_stem과 같은 규칙으로 "이름 압축 풀기" 폴더명을 만듭니다.
    private func archiveStem(_ url: URL) -> String {
        let name = url.lastPathComponent
        let lower = name.lowercased()
        for suffix in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] where lower.hasSuffix(suffix) && name.count > suffix.count {
            return String(name.dropLast(suffix.count))
        }
        let stem = url.deletingPathExtension().lastPathComponent
        return stem.isEmpty ? name : stem
    }

    @objc func compress(_ sender: Any?) { sendSelection(action: "compress") }
    @objc func extractHere(_ sender: Any?) { sendSelection(action: "extract", mode: "here") }
    @objc func extractTo(_ sender: Any?) { sendSelection(action: "extract", mode: "named") }

    private func sendSelection(action: String, mode: String? = nil) {
        // Finder는 메뉴 항목을 복제하므로 동작 시점에 공식 API로 선택 경로를 읽습니다.
        guard let selected = FIFinderSyncController.default().selectedItemURLs(), !selected.isEmpty else { return }
        var components = URLComponents()
        components.scheme = "dalzip"
        components.host = action
        var items = selected.map { URLQueryItem(name: "path", value: $0.path) }
        if let mode = mode { items.append(URLQueryItem(name: "mode", value: mode)) }
        components.queryItems = items
        if let url = components.url { NSWorkspace.shared.open(url) }
    }
}
