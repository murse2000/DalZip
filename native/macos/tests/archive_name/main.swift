import Darwin
import Foundation

func expect(_ actual: String, _ expected: String, _ label: String) {
    if actual != expected {
        fputs("FAIL \(label): got \(actual), expected \(expected)\n", stderr)
        exit(1)
    }
}

func check(_ path: String, _ expected: String, _ label: String = "") {
    expect(dalzipArchiveStem(URL(fileURLWithPath: path)), expected, label.isEmpty ? path : label)
}

check("/tmp/archive.zip", "archive")
check("/tmp/한글.tar.gz", "한글")
check("/tmp/report.tar.bz2", "report")
check("/tmp/data.tar.xz", "data")
check("/tmp/data.tar.zst", "data")
check("/tmp/PHOTO.JPG", "PHOTO")
check("/tmp/plain", "plain")
print("DalZip macOS name tests passed")
