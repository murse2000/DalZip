#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d "${TMPDIR:-/tmp}/dalzip-name-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
xcrun swiftc native/macos/ArchiveName.swift native/macos/tests/archive_name/main.swift -o "$tmp/archive-name-test"
"$tmp/archive-name-test"
