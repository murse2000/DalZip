# 검증 기록

2026-09-13 · Apple M5 / 16 GB · macOS Release 빌드

## ZIP 해제 성능

동일 ZIP을 각 3회 해제했습니다. 순서를 번갈아 실행하고 모든 결과를 SHA-256으로 비교했습니다. 파일 캐시가 작동하는 로컬 APFS 결과이며, Windows나 반디집에 대한 성능 비교가 아닙니다. 프로세스 시작 시간도 포함합니다.

| 데이터 | DalZip 중앙값 | macOS unzip 중앙값 | 결과 |
| --- | ---: | ---: | --- |
| 32개 × 4 MiB = 128 MiB | 0.0656초 | 0.4849초 | 전체 SHA-256 일치 |
| 3,000개 × 4 KiB = 11.72 MiB | 0.1241초 | 0.3908초 | 전체 SHA-256 일치 |

큰 파일의 DalZip 첫 실행은 0.4859초, 반복 실행은 0.0560초와 0.0656초였습니다. 개별 결과: artifacts/benchmark.json

재현: `python3 scripts/benchmark.py`

## 기능 및 안전 검증

Rust 테스트 16개 통과: ZIP/7Z/TAR.GZ 왕복, TAR 및 GZ/BZ2/XZ/ZST, 암호화 ZIP/7Z/RAR, 손상 체크섬, 경로 탈출, Unicode/대소문자 충돌, 특수 파일과 링크, 출력 크기 한도, 작업 중 취소, 원본 변경 시 삭제 방지.

TypeScript/Vite 빌드 및 Rust Clippy 검사. macOS 앱 번들과 Windows x64 실행 파일 및 NSIS 설치 패키지 생성.

Windows 설치, 기본 앱 지정, 실제 탐색기 메뉴는 이 Mac의 교차 빌드만으로 검증할 수 없습니다. macOS Finder 확장 로드와 동적 이름 압축 메뉴의 파일 전달, ZIP 우클릭 압축 해제, 결과 내용 일치 및 폴더 자동 열기를 실제 UI에서 확인했습니다. 공개 배포 서명과 공증은 수행하지 않았습니다.

원본 정리 실제 UI 검증: 임시 텍스트 파일을 ZIP으로 생성하고 내용을 원본과 비교했습니다. 검증 후 원본이 소스 폴더에서 사라지고 macOS 휴지통에 1,000바이트 파일로 존재하는 것을 확인했습니다. 테스트 후 원본 정리 설정을 기본 꺼짐으로 복구했습니다. macOS DMG와 Windows 설치 파일의 SHA-256 재검증 및 macOS 앱의 깊은 서명 검사를 통과했습니다.

## v0.1.1 공개 및 업데이트 검증

- 공개 저장소: https://github.com/murse2000/DalZip
- 릴리스: v0.1.0, v0.1.1. 최신 피드의 버전 및 darwin-aarch64/windows-x86_64 파일 매핑을 실제 HTTPS URL에서 확인했습니다.
- 업데이트 UI 테스트 6개: 알림만 표시, 나중에 선택 시 미설치, 작업 중 차단, 동의 후에만 설치, 실패 시 잠금 해제, 최신 버전 판정 및 동의 시점 재검사. 기존 Rust 테스트 16개와 Clippy/TypeScript 검사도 통과했습니다.
- macOS: 업데이트 기능이 포함된 검증용 낮은 버전(0.1.0) 앱을 별도 폴더에서 실행했습니다. 자동 알림, 나중에 선택 후 바이너리 해시 유지, 동의 후 공개 v0.1.1 설치와 프로세스 재시작, 최신 버전 안내를 확인했습니다. 실제 공개 v0.1.0은 업데이터가 없으므로 최초 v0.1.1 수동 설치가 필요합니다.
- 업데이트 후 macOS 앱의 깊은 서명 검사와 Finder 확장 포함을 확인했습니다.
- Windows: 일회용 GitHub Windows 러너에 공개 v0.1.0을 설치하고 이전 탐색기 DLL을 메모리에 로드한 상태에서, 업로드한 v0.1.1 설치 파일로 업그레이드했습니다. 새 DLL의 설치 및 COM 등록 경로를 확인하고 제거까지 성공했습니다. 검증 실행: https://github.com/murse2000/DalZip/actions/runs/34706661790
- 정상 macOS/Windows 업데이트 파일의 minisign 서명 확인 및 변조 파일 거부를 확인했습니다. 업로드한 6개 파일을 다시 내려받아 SHA-256을 확인했습니다.
- 업데이트 개인 키는 Git 추적 파일에 포함되지 않았습니다. Windows의 앱 내 업데이트 동의 화면과 실제 탐색기 표시 여부는 로컬 Windows UI에서 별도로 확인할 수 있습니다.

## 2026-12-20 · 압축/해제 가속, 암호 설정, Bandizip 비교

Windows 11 x64 · Intel Core i9-13900K(32 논리 프로세서) · 127.7 GB RAM · Release 빌드 · 로컬 디스크 캐시 상태에서 측정했습니다. 다른 하드웨어에 대한 보장은 아닙니다.

### 최적화 전후 (DalZip, 중앙값, 2~3회)

압축은 빠르게(수준 1), 해제는 각 ZIP을 별도 폴더에 해제한 wall time입니다.

| 데이터 | 압축 전 | 압축 후 | 해제 전 | 해제 후 |
| --- | ---: | ---: | ---: | ---: |
| 32개 × 4 MiB = 128 MiB | 0.83초 | 0.18초 | 0.14초 | 0.057초 |
| 3,000개 × 4 KiB = 11.72 MiB | 0.64초 | 0.16초 | 0.56초 | 0.57초 |
| 64개 × 2 MiB 텍스트 = 128 MiB | 0.09초 | 0.03초 | 0.22초 | 0.23초 |
| 1개 × 256 MiB 단일 파일 | 1.60초 | 0.55초 | 0.63초 | 0.58초 |
| 8개 × 16 MiB JPEG(이미 압축) = 128 MiB | 1.57초 | 0.17초 | 0.056초 | 0.062초 |

- 압축: 여러 파일은 파일 단위 병렬(최대 16스레드), 8 MiB 이상 단일 파일은 1 MiB 청크 병렬 deflate, 이미 압축된 형식은 Stored 자동 저장.
- 해제: 전역 rayon 풀(최대 16스레드), 큰 파일 우선 처리, 256 KiB 읽기 버퍼. 작은 파일 3,000개는 파일 생성 오버헤드가 지배적이어서 개선폭이 작습니다.

### Bandizip 7.46 Beta(bz.exe) 비교 (중앙값, 3회)

압축입니다. 표준은 DalZip 수준 6, Bandizip `-l:5`입니다.

| 수준 | 데이터 | DalZip | Bandizip | DalZip 배수 | DalZip 크기 | Bandizip 크기 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 빠르게 | mixed 128 MiB | 0.180초 | 0.255초 | 1.41배 | 71,566,092 | 67,577,604 |
| 빠르게 | small 11.72 MiB | 0.164초 | 1.017초 | 6.19배 | 7,065,310 | 6,997,252 |
| 빠르게 | text 128 MiB | 0.031초 | 0.202초 | 6.46배 | 1,688,074 | 894,270 |
| 빠르게 | big 256 MiB 단일 | 0.554초 | 0.420초 | 0.76배 | 143,123,878 | 135,137,758 |
| 빠르게 | media 128 MiB | 0.170초 | 0.329초 | 1.94배 | 134,219,694 | 134,266,346 |
| 표준 | mixed 128 MiB | 0.214초 | 0.276초 | 1.29배 | 67,561,332 | 67,346,658 |
| 표준 | small 11.72 MiB | 0.164초 | 1.062초 | 6.49배 | 6,891,200 | 6,966,563 |
| 표준 | text 128 MiB | 0.030초 | 0.221초 | 7.44배 | 860,968 | 427,981 |
| 표준 | big 256 MiB 단일 | 0.626초 | 0.416초 | 0.66배 | 135,115,025 | 134,675,933 |
| 표준 | media 128 MiB | 0.173초 | 0.306초 | 1.77배 | 134,219,694 | 134,266,346 |
| 최고 | mixed 128 MiB | 0.216초 | 0.299초 | 1.38배 | 67,367,924 | 67,346,658 |
| 최고 | small 11.72 MiB | 0.169초 | 1.012초 | 5.99배 | 6,857,951 | 6,966,563 |
| 최고 | text 128 MiB | 0.037초 | 0.229초 | 6.17배 | 405,019 | 427,981 |
| 최고 | big 256 MiB 단일 | 0.670초 | 0.408초 | 0.61배 | 134,658,367 | 134,675,933 |
| 최고 | media 128 MiB | 0.164초 | 0.311초 | 1.89배 | 134,219,694 | 134,266,346 |

해제입니다. 입력은 두 도구의 빠르게(수준 1) ZIP입니다.

| ZIP 출처 | 데이터 | DalZip | Bandizip | DalZip 배수 |
| --- | --- | ---: | ---: | ---: |
| DalZip | mixed | 0.057초 | 0.090초 | 1.58배 |
| DalZip | small | 0.568초 | 1.456초 | 2.56배 |
| DalZip | text | 0.229초 | 0.247초 | 1.08배 |
| DalZip | big | 0.577초 | 0.755초 | 1.31배 |
| DalZip | media | 0.062초 | 0.099초 | 1.60배 |
| Bandizip | mixed | 0.053초 | 0.091초 | 1.70배 |
| Bandizip | small | 0.574초 | 1.601초 | 2.79배 |
| Bandizip | text | 0.232초 | 0.255초 | 1.10배 |
| Bandizip | big | 0.297초 | 0.279초 | 0.94배 |
| Bandizip | media | 0.068초 | 0.110초 | 1.60배 |

- DalZip은 다중 파일 압축에서 1.3~7.4배 빠르지만, 256 MiB 단일 파일 압축은 반디집이 1.3~1.6배 빠릅니다. DalZip의 단일 파일 압축은 청크 병렬 deflate 후 ZIP을 게시하는 2단계 I/O이고, 반디집은 단일 패스로 씁니다.
- 반디집 7.46 Beta CLI는 병렬 해제 중 비결정적으로 CRC 오류를 보고하고 종료 코드 2를 반환하는 경우가 있었습니다(반디집이 만든 ZIP에서도 발생). `bz t` 무결성 검사와 Python SHA-256 내용 비교는 모두 통과했습니다.

### 암호화 및 호환성 검증

- Rust 테스트 24개 통과. ZIP(AES-256)과 7Z(AES-256, 헤더 평문) 생성 후 암호 없음 `PASSWORD_REQUIRED`, 틀린 암호 실패, 올바른 암호 해제, 원본 정리 검증까지 확인했습니다. TAR.GZ 암호 설정은 거부합니다.
- 반디집 7.46으로 ASCII 암호 ZIP(AES-256, 다중 파일 병렬·단일 파일) `bz t` All OK, 한글 암호 7Z All OK 및 내용 32/32 일치, 틀린 암호 거부를 확인했습니다. 한글 암호 ZIP은 반디집 CLI 인자 인코딩 한계로 CLI 검증하지 못했고 DalZip 자체 테스트로만 확인했습니다.
- 병렬 단일 파일 ZIP은 Python `zipfile.testzip()`이 정상(`None`)이고, 반디집 해제 내용이 SHA-256으로 일치했습니다.
- UI 테스트 6개, `npm run check`(TypeScript/Vite/Clippy) 통과. Windows 탐색기 확장 DLL 빌드 성공.

## v0.1.2 공개 검증

- 공개 릴리스: https://github.com/murse2000/DalZip/releases/tag/v0.1.2 (Latest, 2026-12-19T16:42:56Z)
- GitHub Actions run: https://github.com/murse2000/DalZip/actions/runs/50511668874 — macOS·Windows 빌드, 테스트, 서명, Windows 업그레이드 테스트(v0.1.0 → v0.1.2), 릴리스 공개가 모두 성공했습니다.
- 1차 run(50510376787)은 macOS에서 Windows 경로를 가정한 테스트 1개가 실패해 릴리스가 공개되지 않았고, 테스트를 플랫폼 독립적으로 수정(420b81f)한 뒤 v0.1.2 태그를 다시 푸시했습니다.
- 공개 자산: `DalZip-0.1.2-arm64.dmg`, `DalZip-0.1.2-arm64.app.tar.gz`(+`.sig`), `DalZip-0.1.2-x64-setup.exe`(+`.sig`), `latest.json`, `SHA256SUMS.txt`.
- 업데이트 피드 확인: https://github.com/murse2000/DalZip/releases/latest/download/latest.json → `version` 0.1.2, `darwin-aarch64`/`windows-x86_64` URL과 서명 포함.
- v0.1.1 앱에서의 실제 업데이트 설치는 로컬에서 재현하지 않았고, 공개 피드와 서명 파일 존재를 확인했습니다.

## 2026-12-20 · 미배포 개선 검증(v0.1.3 후보)

Windows 11 x64 · Intel Core i9-13900K(32 논리 프로세서) · Release 빌드 · 로컬 디스크 캐시 상태에서 측정했습니다.

### 성능 (중앙값, 3회)

| 항목 | 개선 전 | 개선 후 | 비고 |
| --- | ---: | ---: | --- |
| ZIP 256MiB 단일 파일 (빠르게·수준 1) | 0.554초 | 0.384초 | 1-pass ZIP64 작성. Bandizip 7.46(0.420초)보다 빠름 |
| ZIP 256MiB 단일 파일 (표준·수준 6) | 0.626초 | 0.469초 | Bandizip 0.416초 대비 0.89배 |
| 7Z 128MiB mixed 32파일 (수준 1) | 14.645초 | 1.710초 | 파일별 독립 블록 병렬. 8.6배 |
| 7Z 256MiB 단일 파일 (수준 1) | - | 5.059초 | LZMA2 내부 청크 병렬(MT) |

- ZIP 1-pass는 첫 실행(콜드 캐시) 1.104초, 이후 0.38초였습니다. 256MiB 단일 파일 ZIP 크기는 143,123,878바이트로 기존 2-pass(143,117,722)와 0.004% 차이입니다.
- ZIP 압축은 병렬 청크 스트림을 최종 파일에 직접 기록하고 로컬 헤더를 패치합니다. ZIP64가 필요하면 로컬/중앙 extra와 ZIP64 EOCD64·locator를 작성합니다(강제 ZIP64 소형 파일로 경로 검증).
- 7Z는 `prepare_block`+`push_prepared_block`으로 파일별 병렬 압축(입력 배치 상한 256MiB)하고, 8MiB 이상 단일 파일은 `Lzma2Options::from_level_mt`로 압축합니다. 폴더(파일)마다 새 AES salt/IV를 사용합니다.
- 해제는 256KiB 순차 읽기 힌트(`FILE_FLAG_SEQUENTIAL_SCAN`)를 추가했습니다.

### 호환성 검증 (Bandizip 7.46 Beta CLI)

| 파일 | 무결성(`bz t`) | 해제·내용 | 비고 |
| --- | --- | --- | --- |
| ZIP 1-pass 256MiB 단일 파일 | All OK | - | Python `zipfile.testzip()` None |
| 강제 ZIP64 단일 파일 | All OK | 일치 | Python `zipfile.testzip()` None |
| AES-256 병렬 ZIP(ASCII 암호) | All OK | 트리 일치 | 중앙 디렉터리 메서드 99 확인 |
| ZipCrypto ZIP | All OK | 트리 일치 | |
| AES-256 병렬 7Z | All OK | 트리 일치 | 틀린 암호 거부 |
| 7Z 파일 이름(헤더) 암호화 | 암호 없음 거부, 암호 All OK | 트리 일치 | |

- Rust 테스트 31개 통과: 잘못된 암호를 `PASSWORD_INCORRECT`로 구분(ZIP AES·ZipCrypto·7Z·RAR), ZIP64, ZipCrypto 생성, 7Z 병렬/MT/헤더 암호화, `(2)` 대안 폴더, no-replace rename, 크기·수정 시각 변경 감지, AES 병렬 ZIP 중앙 메서드 99·ZIP64 조합, Tauri 생성 요청 구조체 역직렬화.
- Vitest 12개 통과: 기존 updater 6개, `src/format.ts` 3개, `src/dialogs.ts`(Enter 제출·취소·ESC·재시도 안내) 3개. Windows 탐색기 확장 C++ 단위 테스트(`DalZipShellTest`) 통과, `npm run check`(TypeScript/Vite/Clippy) 통과.
- 구조 후속: ZIP 작성 경로를 `src-tauri/src/zip_writer.rs`로 분리하고, Tauri `create_archive` 요청을 `CreateArchiveArgs` 구조체로 정리했습니다.
- 미완·보류: 단일 큰 파일 ZIP 해제 병렬 inflate(zip 리더가 순차 스트림), 압축률 백엔드 교체(zlib-ng/libdeflate/Zopfli), TAR.GZ 병렬 압축(gzip 스트림 호환성), Windows 11 주 컨텍스트 메뉴(MSIX·서명 필요), 코드 서명·공증(인증서 없음), Swift 단위 테스트(Xcode 테스트 타깃 없음).

## 2026-12-20 · v0.1.3 최종 후보 검증

Release 빌드(`compress_bench`, 3회 중앙값, Windows 11 x64 Core i9-13900K 32 논리 프로세서) 기준입니다. 모두 같은 256MiB `big`, 128MiB `mixed` 데이터입니다.

| 항목 | 1차 후보 | 최종 후보 | 비고 |
| --- | ---: | ---: | --- |
| ZIP 256MiB 단일 파일, 빠르게(1) | 0.384초 | 0.249초 | 첫 실행 콜드 캐시 1.071초. Bandizip 0.420초 |
| ZIP 256MiB 단일 파일, 표준(6) | 0.469초 | 0.306초 | Bandizip 0.416초 |
| AES-256 ZIP 256MiB 단일 파일, 빠르게(1) | - | 0.288초 | ASCII 비밀번호, `bz t` All OK |
| AES-256 ZIP 256MiB 단일 파일, 표준(6) | - | 0.384초 | Bandizip `bz t` All OK·해제 트리 일치 |
| 7Z 128MiB mixed 32파일(1) | 1.710초 | 1.472초 | 파일별 독립 블록 병렬, `bz t` All OK |
| 7Z 256MiB 단일 파일(1) | 5.059초 | 2.782초 | LZMA2 MT 스레드 상한 32, `bz t` All OK |

- ZIP 1-pass는 읽기 스레드 prefetch(`sync_channel` 2, 16청크 window)로 압축·쓰기와 읽기를 겹칩니다. AES-256 단일 파일도 같은 병렬 경로에서 PBKDF2-HMAC-SHA1 키 유도 후 청크별 AES-CTR 암호화와 HMAC-SHA1 인증 코드를 적용합니다.
- 7Z는 코어 수 기준 MT 상한(레벨 9는 16, 그 외 32)을 두고, 파일 수가 적을 때 남는 스레드를 파일별 LZMA2 MT에 배분합니다.
- 최종 Rust 테스트 31개, Vitest 12개, Windows 탐색기 확장 C++ 테스트, `npm run check` 통과. Release 바이너리는 최종 코드 기준으로 다시 빌드했습니다.

## v0.1.3 공개 검증

- 공개 릴리스: https://github.com/murse2000/DalZip/releases/tag/v0.1.3 (Latest, 2026-12-20T04:04:18Z)
- GitHub Actions run: https://github.com/murse2000/DalZip/actions/runs/50577388093 — macOS·Windows 빌드, 테스트, 서명, Windows 업그레이드 테스트(v0.1.0 → v0.1.3, 이전 탐색기 DLL이 로드된 상태), 릴리스 공개가 모두 성공했습니다.
- 공개 자산: `DalZip-0.1.3-arm64.dmg`, `DalZip-0.1.3-arm64.app.tar.gz`(+`.sig`), `DalZip-0.1.3-x64-setup.exe`(+`.sig`), `latest.json`, `SHA256SUMS.txt`.
- 업데이트 피드 확인: https://github.com/murse2000/DalZip/releases/latest/download/latest.json → `version` 0.1.3, `darwin-aarch64`/`windows-x86_64` URL과 minisign 서명(420/416바이트), 릴리스 노트 포함.
- v0.1.2 앱에서의 실제 자동 업데이트 설치는 로컬에서 재현하지 않았고, 공개 피드·서명 검증, 업데이트 동의 UI 단위 테스트 6개, Windows 설치 파일 업그레이드 테스트로 확인했습니다. 0.1.0 사용자는 v0.1.1 이상을 한 번 직접 설치해야 합니다.

## 2026-12-20 · v0.1.4 후보 추가 검증

v0.1.3 공개 후 추천 항목을 진행한 결과입니다. 아직 버전을 올리거나 새 릴리즈를 만들지 않은 작업 트리 기준입니다.

### 실제 인앱 업데이트 (Windows 11)

- 설치된 v0.1.2 앱(`dalzip.exe` FileVersion 0.1.2, 레지스트리 DisplayVersion 0.1.2)을 WebView2 원격 디버깅으로 실행해 공개 피드를 읽는 실제 UI를 확인했습니다.
- 시작 직후 `DalZip 0.1.3 새 버전이 있습니다.` 배너가 표시됐고, **업데이트 확인**을 눌러 v0.1.3 릴리스 노트와 동의 대화상자를 확인했습니다.
- **업데이트 설치**를 누른 뒤 `업데이트 다운로드 16%` → `서명 검증 완료 · 설치 후 다시 시작합니다…` 상태를 거쳐 앱이 종료·재시작됐습니다.
- 재시작 후 `dalzip.exe` FileVersion/ProductVersion이 0.1.3으로 바뀌었고, `%LOCALAPPDATA%\DalZip\shell\DalZipShell-0.1.3.dll`이 생성·등록됐으며, 최신 버전이므로 업데이트 배너가 숨겨진 것을 확인했습니다.
- macOS에서의 동일한 로컬 인앱 업데이트 실행은 이 Windows 환경에서 수행할 수 없어 macOS CI 빌드·업데이트 피드·서명 검증으로 대체했습니다.

### 단일 큰 ZIP 해제 실측 (256MiB, 3회 중앙값)

| 도구 | 중앙값 | 비고 |
| --- | ---: | --- |
| DalZip | 0.369초 | 실행 0.364/0.372/0.369초 |
| Bandizip 7.46 Beta CLI | 0.582초 | 알려진 Beta CRC 오류로 종료 코드 2, 출력 SHA-256 일치 |
| Python `zipfile` | 0.857초 | SHA-256 일치 |

DalZip이 이미 Bandizip보다 1.58배, Python보다 2.32배 빨라 병렬 inflate 구현은 실익이 없다고 판단해 보류했습니다.

### TAR.GZ 2MiB 다중 gzip 멤버 병렬 압축 (3회 중앙값)

| 데이터 | 이전 | 병렬 | 배수 | 크기 이전 → 이후 |
| --- | ---: | ---: | ---: | --- |
| 128MiB mixed, 빠르게(1) | 0.552초 | 0.125초 | 4.4배 | 71,563,692 → 71,566,159 |
| 128MiB mixed, 표준(6) | 0.904초 | 0.148초 | 6.1배 | 67,629,201 → 67,587,811 |
| 256MiB big, 빠르게(1) | 1.093초 | 0.212초 | 5.2배 | 143,117,571 → 143,122,543 |
| 256MiB big, 표준(6) | 1.755초 | 0.251초 | 7.0배 | 135,132,036 → 135,111,547 |

- TAR 스트림을 2MiB 단위로 나눠 각각 독립 gzip 멤버로 병렬 압축하고 완료 순서와 무관하게 순서대로 이어 붙입니다. 8MiB 미만이거나 단일 스레드이면 기존 단일 멤버 경로를 유지합니다.
- 32파일 128MiB mixed 결과를 Bandizip `bz t`/해제, Python `tarfile`, Windows `tar.exe`로 검증해 모두 종료 코드 0 및 상대 경로별 SHA-256 32/32 일치를 확인했습니다.

### ZIP 압축률 백엔드 비교 실험 (2MiB 표본, raw deflate)

기존 zlib-rs를 유지할지 판단하기 위한 독립 실험입니다. 프로덕션 의존성은 바꾸지 않았습니다.

| 표본 | zlib-rs 표준(6) | zlib-rs 최고(9) | libdeflate 12 | Zopfli 5회 |
| --- | ---: | ---: | ---: | ---: |
| text 2MiB | 13,297B / 0.0008초 | 6,172B / 0.0019초 | 6,253B / 0.0295초 | 6,201B / 4.0165초 |
| mixed 2MiB | 2,097,797B / 0.0311초 | 2,097,792B / 0.0310초 | 2,097,327B / 0.0321초 | 2,097,322B / 0.8139초 |

zlib-rs 최고 등급이 text 표본에서 가장 작았고, mixed 표본의 차이는 0.02% 수준이면서 Zopfli는 수십 배 느렸습니다. 새 백엔드·의존성·UI 옵션은 채택하지 않았습니다.

### 보강 테스트·보류 항목

- TAR.GZ 병렬 다중 멤버 왕복 테스트를 추가해 Rust 테스트 32개가 통과했습니다. Vitest 12개, Windows C++ `DalZipShellTest`, `npm run check`도 통과했습니다.
- macOS `FinderSync.swift`의 이름 계산을 `native/macos/ArchiveName.swift`로 분리하고 `native/macos/tests/archive_name/main.swift` + `scripts/test-macos-native.sh`를 추가했습니다. Windows에는 Swift 도구체인이 없어 로컬 실행하지 못했고 macOS CI 단계에서 실행합니다.
- Windows 11 주 컨텍스트 메뉴(MSIX): `MakeAppx`로 sparse MSIX 패키징하고 임시 자체 서명 코드 서명 인증서(제목과 매니페스트 Publisher 일치)로 `signtool` 서명까지 성공했습니다. 그러나 서명 인증서를 `CurrentUser\Root`에 신뢰시키는 작업은 관리자/UI 확인이 필요해 `Add-AppxPackage -ExternalLocation`이 `0x800B0109`(신뢰할 수 있는 루트 없음)로 실패했고, 서명 없는 패키지는 `0x80073D2C`(개발자 모드 아님)로 실패했습니다. 공개 배포용 코드 서명 인증서와 관리자 권한이 없어 앱 통합은 보류했으며, 검증하지 않은 등록 코드는 포함하지 않았습니다.
- 코드 서명·공증 역시 외부 인증서가 없어 보류했습니다.

## 2026-12-20 · 추가 기능 전체 적용 검증(v0.1.4 후보)

v0.1.3 공개 후 제안한 추가 기능 7가지를 작업 트리에 구현해 검증했습니다. 버전 범프·커밋·릴리즈는 아직 하지 않았습니다.

### 구현 내용

- **선택 추출·검색**: 압축 화면에서 이름·경로 검색, 표시 항목 전체 선택, 항목별 체크와 선택 용량 표시를 제공합니다. 선택한 인덱스만 ZIP·7Z·RAR·TAR·스트림 해제에 반영하며, 기존 경로 안전성·해제 한도 검사를 유지합니다. 7Z는 라이브러리 열거 순서가 폴더와 파일에서 달라 이름 기준으로 선택을 매핑합니다.
- **분할 압축·분할 아카이브 해제**: 모든 생성 형식에서 `분할 크기`를 선택하면 `<이름>.<형식>.001`, `.002`… 연속 볼륨으로 기록합니다. 볼륨은 임시 파일에 합쳐 기존 형식 리더로 검사·해제하며, 중간 볼륨이 없으면 누락 오류로 중단합니다. CLI는 `--split-mb N`을 지원합니다.
- **추가 생성 포맷·ZIP Zstd**: TAR.ZST·TAR.XZ·TAR.BZ2 생성을 추가하고, ZIP 생성 시 Deflate(기본) 또는 Zstd를 선택할 수 있게 했습니다. ZIP Zstd도 AES-256/ZipCrypto 암호화와 함께 동작합니다.
- **레거시 ZIP 파일 이름**: UTF-8 플래그가 없는 ZIP의 원시 이름 바이트를 CP949(EUC-KR)와 Shift-JIS로 자동 감지하며, ZIP 화면의 `ZIP 이름` 선택으로 `auto`/`cp949`/`shift_jis`를 직접 지정할 수 있습니다. UTF-8 ZIP 이름은 수동 설정과 무관하게 유지됩니다.
- **무결성 검사**: 압축을 풀지 않고 ZIP·7Z·RAR·TAR·단일 스트림의 CRC·체크섬·데이터를 검사하고 문제 항목 목록을 반환합니다. 앱의 `무결성 검사` 버튼과 CLI `verify`에서 사용하며, CLI는 문제 발견 시 종료 코드 1을 반환합니다.
- **CLI·자동화**: `src-tauri/src/bin/dalzip-cli.rs`에 `inspect`, `extract`, `create`, `verify`, `help`, `version`을 구현했습니다. `--json`, 종료 코드(0/1/2), `--password-stdin`, `DALZIP_PASSWORD`, `--encoding`, `--split-mb`, `--zip-zstd` 등을 지원합니다.
- **속도·남은 시간 표시**: 진행률 패널에 처리 속도와 ETA를 추가하고 `src/format.ts`의 `eta` 함수와 Vitest 테스트를 추가했습니다.

### 자동 테스트

- Rust 라이브러리 테스트 38개, CLI 테스트 1개 통과. 추가 테스트: 선택 추출(ZIP·TAR.GZ·7Z, 잘못된 선택 거부), ZIP Zstd·분할 볼륨 왕복과 누락 볼륨, TAR.ZST/XZ/BZ2 왕복, CP949/Shift-JIS 자동·수동 이름과 UTF-8 유지, 손상 ZIP·TAR.GZ와 암호 오류 무결성 검사.
- Vitest 13개 통과(ETA 형식 테스트 추가), `npm run build`(TypeScript/Vite), `cargo clippy --all-targets -- -D warnings` 통과.
- CLI 수동 스모크 테스트 통과: JSON 생성·목록·검증·해제, Zstd ZIP, 1MiB 분할 ZIP과 중간 볼륨 누락 오류, TAR.ZST/XZ/BZ2, `--password-stdin`, 잘못된/누락 암호, 손상 ZIP 검사(종료 코드 1), CP949 레거시 ZIP 자동/수동 이름.

### 외부 호환성

- Bandizip 7.46 Beta CLI `bz t`: `zstd.zip`, `parts.zip.001`, `archive.tar.zst`, `archive.tar.xz`, `archive.tar.bz2`, AES-256+Zstd ZIP 모두 All OK. `parts.zip.001`은 Bandizip으로 실제 해제해 원본 트리 크기·내용을 확인했습니다.
- RAR 무결성 검사: `tests/fixtures/version.rar`, 암호 걸린 `encrypted.rar`(올바른 암호 정상, 틀린 암호 `PASSWORD_INCORRECT`)를 CLI로 확인했습니다.

### 한계와 남은 확인

- 분할 형식은 `.001`부터 시작하는 순차 볼륨입니다. 표준 `.z01` 스팬 ZIP과 분할 RAR 해제는 지원하지 않습니다. 분할 볼륨 검사·해제는 합친 임시 파일을 사용하므로 원본 크기만큼 임시 디스크 공간이 필요합니다.
- ZIP Zstd는 Bandizip 7.46 및 최신 일부 도구에서 지원되지만 모든 운영체제 기본 해제 도구와 호환되는 것은 아니므로 기본값은 Deflate로 유지했습니다.
- 선택 추출·인코딩·무결성·새 생성 옵션의 전체 GUI 수동 시나리오는 Windows 데스크톱 앱에서 추가 확인이 필요합니다. 이번 라운드에서는 TypeScript/Vite 빌드와 Vitest, Tauri 명령·백엔드·CLI 테스트로 검증했습니다.
- v0.1.3이 최신 공개 릴리스이며, 위 변경은 커밋되지 않은 작업 트리에 있습니다.

## v0.1.4 공개 및 v0.1.5 수정 릴리즈 검증

### v0.1.4 Windows 패키징 문제와 수정

- v0.1.4 GitHub Actions run `50596498747`(macOS·Windows·release)은 성공했고 2026-12-20T07:46:20Z에 공개됐습니다.
- 공개된 v0.1.4 Windows 설치 파일(`DalZip-0.1.4-x64-setup.exe`)을 별도 폴더에 설치해 보니 `dalzip-cli.exe`만 설치되고 주 실행 파일 `dalzip.exe`가 누락되는 문제를 발견했습니다. `src-tauri/src/bin/dalzip-cli.rs` 추가 이후 Tauri가 보조 바이너리를 주 번들 바이너리로 선택한 것이 원인이었습니다.
- 즉시 v0.1.4를 pre-release로 전환하고 latest 해제 및 철회 안내로 제목·본문을 수정해 `latest` 업데이트 피드가 v0.1.3을 유지하도록 했습니다.
- `src-tauri/Cargo.toml`에 `default-run = "dalzip"`을 추가(커밋 `2572ccb`)하고 v0.1.5로 버전을 올렸습니다(커밋 `cac4e35`). 로컬 NSIS 빌드 설치 폴더에서 `dalzip.exe` 0.1.5, `DalZipShell-0.1.5.dll` 설치와 앱 실행을 먼저 확인한 뒤 v0.1.5를 태그·푸시했습니다.

### v0.1.5 공개 검증

- 공개 릴리스: https://github.com/murse2000/DalZip/releases/tag/v0.1.5 (Latest, 2026-12-20T08:11:42Z)
- GitHub Actions run: https://github.com/murse2000/DalZip/actions/runs/50598693357 — macOS(`macos-15`), Windows(`windows-latest`), release 작업 모두 성공했습니다. macOS Swift 이름 테스트 단계도 통과했습니다.
- 공개 자산: `DalZip-0.1.5-arm64.dmg`, `DalZip-0.1.5-arm64.app.tar.gz`(+`.sig`), `DalZip-0.1.5-x64-setup.exe`(+`.sig`), `latest.json`, `SHA256SUMS.txt`.
- 업데이트 피드: https://github.com/murse2000/DalZip/releases/latest/download/latest.json → `version` 0.1.5, `darwin-aarch64`/`windows-x86_64` URL과 minisign 서명(420/416바이트), 릴리스 노트 포함. `latest.json` SHA-256(`fdab821e...`)이 공개 `SHA256SUMS.txt`와 일치하며 GitHub latest API도 v0.1.5를 반환합니다.
- 공식 Windows 설치 파일 `DalZip-0.1.5-x64-setup.exe` SHA-256은 `a435c370c7e2541905bed37b37e3a4997fbcbfa7fe3b4722587f7d2deb7a9cd8`로 공개 체크섬과 일치합니다. 별도 폴더에 새로 설치해 `dalzip.exe` 0.1.5(16,847,872바이트), `dalzip-cli.exe` 0.1.5, `DalZipShell-0.1.5.dll`을 확인했고 `dalzip-cli --version`이 0.1.5를 출력하며 앱이 `DalZip` 창으로 실행되는 것을 확인했습니다.
- 실제 인앱 업데이트 검증(v0.1.3 → v0.1.5, Windows 11): v0.1.3을 설치해 실행하자 `DalZip 0.1.5 새 버전이 있습니다.` 배너와 v0.1.5 릴리스 노트 동의 대화상자가 표시됐습니다. `업데이트 설치` 후 서명 검증·재시작을 거쳐 `dalzip.exe` 0.1.5, `dalzip-cli.exe`, `DalZipShell-0.1.5.dll` 설치 및 COM 등록을 확인했고 업데이트 배너가 사라졌습니다.
- v0.1.4를 이미 설치해 `dalzip.exe`가 없는 사용자는 앱 내 업데이트를 실행할 수 없으므로 v0.1.5 Windows 설치 파일을 직접 설치해야 합니다. v0.1.3 및 정상 설치된 이전 버전 사용자는 앱 내 동의 기반 업데이트를 사용할 수 있습니다.

## 2026-12-21 · 탐색기 우클릭 압축 해제 전용 진행 창

- 탐색기 우클릭 해제(`--extract`, `--extract-to`) 요청을 메인 창 대신 별도 `extract` WebView 창(`extract.html`, 520×280)으로 라우팅하도록 변경했습니다. 메인 창은 시작 시 숨김 상태로 생성되고 일반 실행·파일 열기·압축 요청에서만 표시됩니다.
- 진행 창은 파일 이름, 해제 방식, 진행률, 현재 파일, 처리량, 처리 속도, 경과 시간, 남은 시간을 표시합니다. 진행 중 **취소**, 완료 후 **폴더 열기**와 **닫기**를 제공하며, 완료 시 압축 풀린 폴더를 자동으로 엽니다.
- 암호화된 압축 파일은 진행 창 안의 암호 대화상자에서 입력받고, 틀린 암호는 다시 입력받습니다. 진행 중 창을 닫으면 작업을 취소하고, 메인 창이 숨겨진 상태라면 창을 닫을 때 프로세스가 종료됩니다.
- 같은 프로세스에서 일반 실행으로 메인 창을 연 뒤 두 번째 인스턴스로 우클릭 해제를 요청하면, 메인 창은 그대로 두고 진행 창만 추가로 열립니다.
- 검증(Windows 11, 디버그 번들 빌드 `tauri build --debug --no-bundle` + WebView2 CDP):
  - `--extract-to small.zip`: 메인 창 없이 `extract.html`만 표시되고, 완료 후 `sample` 폴더와 파일 2개가 생성되며 자동으로 폴더를 열었습니다. **닫기** 클릭 후 프로세스가 정상 종료했습니다.
  - `--extract small.zip`: 압축 파일이 있는 폴더에 직접 해제되고 완료 후 해당 폴더를 자동으로 열었습니다. 가시 창 목록에 메인 창은 없었습니다.
  - 768MB `large.zip`: 진행 중 `7% · large.bin · 52.9 MB / 768 MB · 528.6 MB/s · 0.1초 · 남은 시간 2초`가 표시됐고, 완료 후 1.43초·2개 파일·자동 폴더 열기 안내를 확인했습니다. 스크린샷으로 레이아웃도 확인했습니다.
  - 암호화된 `secret.zip`: 진행 창 내부 암호 대화상자가 표시되고 올바른 암호 입력 후 해제·폴더 자동 열기를 확인했습니다.
  - 진행 중 **취소**: `압축 풀기 취소` 상태와 `다시 시도`/`닫기` 버튼을 확인했습니다.
  - 일반 실행(인자 없음): 메인 창 `DalZip`이 정상 표시되고 CDP 대상이 `index.html`임을 확인했습니다.
  - 일반 실행 중 두 번째 인스턴스로 `--extract-to` 실행: 프로세스는 1개, 메인 창은 유지되고 진행 창만 열렸으며 진행 창을 닫은 뒤에도 메인 창이 유지됐습니다.
- 자동 검증: Rust 라이브러리 38개 + CLI 1개, Vitest 13개, TypeScript/Vite 빌드, Clippy 통과. 변경 사항은 아직 커밋·릴리즈하지 않았습니다(v0.1.5가 최신 공개 버전).

## v0.1.6 공개 검증

- 공개 릴리스: https://github.com/murse2000/DalZip/releases/tag/v0.1.6 (Latest, 2026-12-21T15:03:44Z)
- GitHub Actions run: https://github.com/murse2000/DalZip/actions/runs/50826772266 — macOS(`macos-15`)·Windows(`windows-latest`) 빌드, 테스트, 서명, Windows 업그레이드 테스트(v0.1.0 → v0.1.6), 릴리스 공개가 모두 성공했습니다.
- 공개 자산: `DalZip-0.1.6-arm64.dmg`(10,253,197B), `DalZip-0.1.6-arm64.app.tar.gz`(9,631,578B + `.sig`), `DalZip-0.1.6-x64-setup.exe`(6,315,425B + `.sig`), `latest.json`(2,403B), `SHA256SUMS.txt`.
- 업데이트 피드: https://github.com/murse2000/DalZip/releases/latest/download/latest.json → `version` 0.1.6, `pub_date` 2026-12-21T15:03:39.884Z, `darwin-aarch64`/`windows-x86_64` URL과 minisign 서명(420/416바이트), 릴리스 노트 포함. `latest.json` SHA-256(`3e5bc331...`)이 공개 `SHA256SUMS.txt`와 일치하고 GitHub latest API도 v0.1.6을 반환합니다.
- Windows 설치 파일 `DalZip-0.1.6-x64-setup.exe`의 SHA-256은 `ae7446426f034c645c0b5200db001544f99294bce7ce715fb55ce9e9c5617997`로 공개 체크섬과 일치합니다.
- 배포 후 로컬 Windows 설치본에서 `dalzip.exe` 0.1.6, `DalZipShell-0.1.6.dll` COM 등록을 확인했고, 탐색기 우클릭 해제 진행 창(`압축 풀기 - <파일명>`)이 실제 설치본에서 정상 표시되는 것을 확인했습니다.

## 2026-12-22 압축 해제 완료 옵션과 UI 개편

- 압축 해제 진행 창 완료 화면에 **자동으로 창 닫기 (3초 후)** 와 **폴더 열기** 체크박스를 추가했습니다. **폴더 열기**가 켜져 있을 때만 완료 후 결과 폴더를 자동으로 열고(기본 켜짐), **자동으로 창 닫기**를 켜면 완료 3초 뒤 진행 창을 닫습니다(기본 꺼짐). 진행 창을 다시 열거나 앱을 다시 실행해도 두 설정이 유지됩니다.
- 두 설정은 `src-tauri/src/extract_settings.rs`의 `get_extract_settings`/`set_extract_settings` 명령으로 앱 설정 폴더의 `extract-settings.json`에 저장합니다.
- 진행 창 크기를 320×150으로 줄이고 상하 여백을 최소화했습니다. 메인 창과 진행 창 모두 OS 제목표시줄을 제거하고 커스텀 타이틀바(드래그 영역, 최소화·최대화/복원·닫기, 진행 창은 최소화·닫기)를 적용했습니다. Windows에서는 `DwmSetWindowAttribute`로 창 모서리를 둥글게 처리합니다.
- 파란색 계열 배경과 강조색을 제거하고 웜 그래파이트 다크 테마와 앰버 강조색으로 메인 앱 전체(시작, 압축 파일, 새로 압축, 설정, 작업 패널, 대화상자)와 진행 창을 재스타일링했습니다.
- 검증(Windows 11, 디버그 번들 + WebView2 CDP, 별도 테스트 식별자):
  - 진행 창 320×150·타이틀바 26px에서 완료/진행/취소/암호 대화상자 화면의 내용 넘침이 없었습니다. 화면 캡처로 DWM 둥근 모서리와 그림자를 확인했습니다.
  - 체크박스 해제 상태를 저장한 뒤 재실행해 꺼진 상태가 유지되고 폴더를 자동으로 열지 않는 것을 확인했습니다. 두 항목을 모두 켜면 재실행에서도 켜짐 상태가 유지되며 3.2초 뒤 자동으로 종료되었습니다. 체크를 해제하면 3초 타이머가 취소되었습니다.
  - 진행 중 타이틀바 닫기 버튼으로 취소 후 0.2초 내 종료, 최소화 버튼으로 `is_minimized`가 true가 되는 것을 확인했습니다.
  - 메인 창에서 타이틀바 최대화/복원(1120×760 ↔ 2560×1392), 최소화, 닫기 동작과 홈·압축 파일·새로 압축·설정 화면 레이아웃을 확인했습니다(`새로 압축` 화면 스크롤 없음).
- 자동 검증: Vitest 13개, Rust 라이브러리 38개 + CLI 1개, `npm run build`, `npm run check`(Clippy 포함) 통과.

## 2026-12-22 우클릭 압축 전용 진행 창

- 우클릭 `--compress`도 메인 창 대신 320×150 전용 `compress` 창(`compress.html`, `src/compress-window.ts`)에서 진행하도록 했습니다. 압축 풀기 창과 동일한 커스텀 타이틀바·진행률·현재 파일·속도·남은 시간·취소·완료 화면 체크박스(자동으로 창 닫기·폴더 열기)를 제공합니다.
- 출력 파일은 `suggest_unique_output`로 첫 항목 옆의 `<대표 이름>.zip`을 자동 선택하며, 이미 있으면 `이름 (2).zip`, `이름 (3).zip`처럼 겹치지 않는 이름을 사용합니다. 표준 ZIP(level 6, 암호 없음)으로 압축하며, 다중 선택은 한 ZIP으로 묶습니다. 저장 창 없이 바로 진행합니다.
- 압축 설정은 `compress-settings.json`에 별도 저장하며(`get_compress_settings`/`set_compress_settings`), 기본값은 자동으로 창 닫기 꺼짐·폴더 열기 켜짐입니다. 폴더 열기는 압축 파일이 있는 상위 폴더를 엽니다.
- `src-tauri/src/lib.rs`에 `compress_pending` 큐, `take_compress_tasks`, `close_compress_window`를 추가하고 창 생성·종료 로직을 압축 풀기와 공통화했습니다. 탐색기에서 온 압축 요청도 메인 창 표시 없이 진행 창을 띄우며, 메인 창이 이미 보이면 진행 창만 닫히고 앱은 유지됩니다.
- 검증(Windows 11, 디버그 번들 + WebView2 CDP, 별도 테스트 식별자):
  - `--compress sample.txt`: 메인 창 숨김(`is_visible=false`), `sample.zip` 생성, 완료 화면에 폴더 열기 켜짐·자동 닫기 꺼짐 기본값 표시.
  - 폴더 열기 해제·자동 닫기 체크 후 저장된 설정이 재실행에서도 유지되고, 기존 `sample.zip`이 있어 `sample (2).zip`으로 생성되었으며 완료 약 3초 뒤 종료되었습니다.
  - 256MB 랜덤 파일 압축 중 진행 화면(진행률·파일·속도·남은 시간)을 확인했고, **취소** 클릭 시 취소 화면과 미완성 파일 정리를, 타이틀바 **닫기** 클릭 시 0.3초 내 취소 종료를 확인했습니다.
  - 다중 선택(`docs` + `sample.txt`)은 `docs.zip` 하나로 생성되었습니다.
  - 메인 창이 보이는 상태에서 두 번째 인스턴스 `--compress` 실행 시 압축 창이 추가되고, 압축 창을 닫아도 메인 창과 앱은 유지되었습니다.
- 자동 검증: Vitest 13개, Rust 라이브러리 39개(`unique_output_avoids_existing_archives` 포함) + CLI 1개, `npm run check`(빌드·Clippy 포함) 통과.

## v0.1.7 공개 검증

- 공개 릴리스: https://github.com/murse2000/DalZip/releases/tag/v0.1.7 (Latest, 2026-12-22T00:13:14Z)
- GitHub Actions run: https://github.com/murse2000/DalZip/actions/runs/50930059023 — `build (macos-15)`·`build (windows-latest)`·`release` 모두 success. macOS/Windows 빌드, 테스트, 서명, Windows 업그레이드 테스트(v0.1.0 → v0.1.7), 릴리스 공개가 모두 성공했습니다. 대상 커밋은 `2e11581b009da9e8bb9c5a023274afbcf7b30c0f`(`chore: release v0.1.7`)입니다.
- 공개 자산: `DalZip-0.1.7-arm64.dmg`(10,266,432B), `DalZip-0.1.7-arm64.app.tar.gz`(9,650,016B + `.sig`), `DalZip-0.1.7-x64-setup.exe`(6,537,539B + `.sig`), `latest.json`(2,766B), `SHA256SUMS.txt`(553B).
- 업데이트 피드: https://github.com/murse2000/DalZip/releases/latest/download/latest.json → `version` 0.1.7, `pub_date` 2026-12-22T00:13:09.483Z, `darwin-aarch64`/`windows-x86_64` URL과 minisign 서명(420/416바이트), 릴리스 노트 포함. `latest.json` SHA-256(`bbde14d9...`)이 공개 `SHA256SUMS.txt`와 일치하고 GitHub latest API도 v0.1.7을 반환합니다. `windows-x86_64` 서명은 공개 `.sig` 파일과 일치합니다.
- Windows 설치 파일 `DalZip-0.1.7-x64-setup.exe`의 SHA-256은 `995d2f730a3b1a841081e7426929a5da9ac566bc293553972c3750e301c54950`로 공개 체크섬과 일치합니다.
- 배포 후 로컬 Windows 설치본을 v0.1.6에서 v0.1.7로 업그레이드했습니다(설치 프로그램 `/S` 종료 코드 0). `dalzip.exe` 0.1.7, `dalzip-cli.exe --version` 0.1.7, `DalZipShell-0.1.7.dll`과 COM CLSID 3개 등록을 확인했습니다.
- 설치본에서 우클릭 압축(`--compress`) 진행 창이 320×150·타이틀바 26px로 표시되고, 완료 화면과 `hello.zip` 생성, **닫기** 클릭 후 0.33초 내 정상 종료(코드 0)를 확인했습니다.

## v0.1.8 이후 작업 창과 탐색기 개선 검증 (2026-12-31, Windows x64)

- `npm run check`의 TypeScript, Vite, Clippy 검사와 Vitest 25개, Rust 라이브러리 41개, CLI 1개가 통과했습니다. Rust 테스트 빌드에서는 MSVC의 LIBCMT 기본 라이브러리 충돌 경고(LNK4098)가 출력됐습니다.
- WebView2에서 설정 변경 직후 두 번째 인스턴스로 작업을 요청하는 도중 창 그리기 이벤트가 중첩되어 앱이 한 번 종료됐습니다. Windows에서 WM_COPYDATA 콜백을 벗어나 다음 이벤트로 창 생성을 넘긴 뒤 동일한 6개 시나리오를 연속 3회 통과했습니다. 테스트용 앱 ID와 프로필로 실행했고 종료 후 임시 폴더 정리도 확인했습니다.
- 설정 이전, 창 사이의 완료 설정 동기화, 시스템·라이트·다크·고대비 테마, 더 큰 글자, 자동 닫기를 확인했습니다. 다중 파일 ZIP과 암호가 있는 7Z를 만들고 해제한 내용을 원본 바이트와 비교했습니다. 목록 정렬 후 선택 유지, 옵션에서 암호 불일치 차단, 암호 입력 취소·재시도, 우클릭 옵션 항상 표시도 확인했습니다.
- 별도로 앱이 꺼진 상태에서 `--compress`로 64 MiB 파일을 전달했습니다. 메인 창은 숨겨진 상태였고, 진행 중 취소하면 임시 결과를 정리했습니다. 재시도 시 기존 ZIP을 보존하고 `(2).zip`을 생성했습니다. 완료 창을 닫으면 프로세스가 정상 종료됐습니다.
- Windows 셸의 Shift 플래그 분기 테스트, NSIS 디버그 패키지 생성, 별도 폴더에서의 구버전 DLL 정리 검사를 통과했습니다. 사용 중인 DLL과 더 최신인 DLL, 무관한 파일, 디렉터리 연결 대상은 보존했고 잠금 해제 후 이전 DLL만 정리했습니다.
- 드롭 영역과 최근 해제 폴더, 옵션의 저장 대화상자는 Tauri 모의 이벤트로 검증했습니다. 탐색기에서의 실제 마우스 조작, 기존 설치본 업그레이드와 COM 재등록, macOS Finder 동작, 원격 GitHub Actions 실행은 이번 로컬 검증 범위에 포함하지 않았습니다.
