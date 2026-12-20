use crate::zip_writer::{
    compression_workers, parallel_single_file, write_zip_parallel, write_zip_single_parallel,
    zip_options,
};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, Once,
    },
    time::{Instant, SystemTime},
};
use unicode_normalization::UnicodeNormalization;
use zip::{ZipArchive, ZipWriter};

pub(crate) type Result<T> = std::result::Result<T, String>;
pub(crate) const MAX_ENTRIES: usize = 100_000;
pub(crate) const BUFFER: usize = 256 * 1024;
pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub directory: bool,
    pub encrypted: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub format: String,
    pub size_known: bool,
    pub path: String,
    pub entries: Vec<Entry>,
    pub total_size: u64,
    pub archive_size: u64,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub completed: u64,
    pub total: u64,
    pub elapsed: f64,
    pub file: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub warning: Option<String>,
    pub path: String,
    pub bytes: u64,
    pub seconds: f64,
    pub files: usize,
    pub parts: usize,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyIssue {
    pub name: String,
    pub error: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub path: String,
    pub format: String,
    pub checked_files: usize,
    pub checked_bytes: u64,
    pub ok: bool,
    pub issues: Vec<VerifyIssue>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameEncoding {
    #[default]
    Auto,
    Cp949,
    ShiftJis,
}
impl NameEncoding {
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value.unwrap_or("auto").trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "cp949" | "euc-kr" | "euckr" | "ms949" => Ok(Self::Cp949),
            "shift_jis" | "shift-jis" | "sjis" | "cp932" => Ok(Self::ShiftJis),
            other => Err(format!(
                "지원하지 않는 ZIP 이름 인코딩입니다: {other} (auto, cp949, shift_jis)"
            )),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cp949 => "cp949",
            Self::ShiftJis => "shift_jis",
        }
    }
}
#[derive(Clone, Copy, Default)]
pub struct ExtractOptions<'a> {
    pub encoding: NameEncoding,
    pub selected: Option<&'a HashSet<usize>>,
}
pub(crate) const PASSWORD_REQUIRED: &str = "PASSWORD_REQUIRED";
pub(crate) const PASSWORD_INCORRECT: &str = "PASSWORD_INCORRECT";
#[derive(Clone, Copy)]
pub struct CreateOptions<'a> {
    pub level: i64,
    pub format: &'a str,
    pub password: Option<&'a str>,
    pub encrypt_header: bool,
    pub zip_crypto: bool,
    pub zip_zstd: bool,
    pub split_size: Option<u64>,
}
impl Default for CreateOptions<'_> {
    fn default() -> Self {
        Self {
            level: 1,
            format: "zip",
            password: None,
            encrypt_header: false,
            zip_crypto: false,
            zip_zstd: false,
            split_size: None,
        }
    }
}
pub(crate) struct Item {
    pub path: PathBuf,
    pub name: String,
    pub directory: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}
// 계획 시점의 크기·수정 시각과 달라진 원본은 압축을 완료하지 않습니다.
pub(crate) fn verify_source(item: &Item) -> Result<()> {
    if item.directory {
        return Ok(());
    }
    let metadata = fs::metadata(&item.path).map_err(|error| {
        format!(
            "압축 중 원본 파일이 변경되었습니다: {} ({error})",
            item.name
        )
    })?;
    if metadata.len() != item.size || metadata.modified().ok() != item.modified {
        return Err(format!("압축 중 원본 파일이 변경되었습니다: {}", item.name));
    }
    Ok(())
}
fn is_exists_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::AlreadyExists
        || matches!(error.raw_os_error(), Some(80 | 183))
}
// 기존 항목을 덮어쓰지 않는 원자적 이름 변경입니다. 대상이 이미 있으면 AlreadyExists를 반환합니다.
fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        unsafe extern "system" {
            fn MoveFileExW(
                existing_file_name: *const u16,
                new_file_name: *const u16,
                flags: u32,
            ) -> i32;
        }
        let from: Vec<u16> = from
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let to: Vec<u16> = to
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let result = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
        if result != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renamex_np(
                from: *const std::ffi::c_char,
                to: *const std::ffi::c_char,
                flags: u32,
            ) -> std::ffi::c_int;
        }
        const RENAME_EXCL: u32 = 0x0000_0004;
        let from = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "경로에 NUL 문자가 있습니다.",
            )
        })?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "경로에 NUL 문자가 있습니다.",
            )
        })?;
        let result = unsafe { renamex_np(from.as_ptr(), to.as_ptr(), RENAME_EXCL) };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renameat2(
                old_dir: std::ffi::c_int,
                old_path: *const std::ffi::c_char,
                new_dir: std::ffi::c_int,
                new_path: *const std::ffi::c_char,
                flags: std::ffi::c_uint,
            ) -> std::ffi::c_int;
        }
        const AT_FDCWD: std::ffi::c_int = -100;
        const RENAME_NOREPLACE: std::ffi::c_uint = 1;
        let from_path = from;
        let to_path = to;
        let from = std::ffi::CString::new(from_path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "경로에 NUL 문자가 있습니다.",
            )
        })?;
        let to = std::ffi::CString::new(to_path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "경로에 NUL 문자가 있습니다.",
            )
        })?;
        let result = unsafe {
            renameat2(
                AT_FDCWD,
                from.as_ptr(),
                AT_FDCWD,
                to.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        // renameat2 미지원 커널은 사전 검사 후 rename으로 대체합니다.
        if matches!(error.raw_os_error(), Some(22 | 38)) {
            if fs::symlink_metadata(to_path).is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    error,
                ));
            }
            return fs::rename(from_path, to_path);
        }
        Err(error)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        if fs::symlink_metadata(to).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "대상이 이미 있습니다.",
            ));
        }
        fs::rename(from, to)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// 선택한 폴더 아래 임시 이름의 새 폴더에 해제합니다.
    Separate,
    /// 선택한 폴더에 바로 해제합니다. 기존 항목과 이름이 겹치면 중단합니다.
    Here,
    /// 선택한 폴더 아래에 압축 파일 이름의 새 폴더를 만들어 해제합니다.
    Named,
}

pub struct Task<'a> {
    pub cancel: &'a AtomicBool,
    done: AtomicU64,
    total: u64,
    start: Instant,
    last: Mutex<Instant>,
    emit: &'a (dyn Fn(Progress) + Sync),
}
impl<'a> Task<'a> {
    pub fn new(cancel: &'a AtomicBool, total: u64, emit: &'a (dyn Fn(Progress) + Sync)) -> Self {
        Self {
            cancel,
            done: AtomicU64::new(0),
            total,
            start: Instant::now(),
            last: Mutex::new(Instant::now()),
            emit,
        }
    }
    pub(crate) fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("작업을 취소했습니다. 미완성 결과를 삭제했습니다.".into())
        } else {
            Ok(())
        }
    }
    pub(crate) fn advance(&self, bytes: u64, file: &str) {
        let done = self.done.fetch_add(bytes, Ordering::Relaxed) + bytes;
        if let Ok(mut last) = self.last.try_lock() {
            if last.elapsed().as_millis() >= 100 || done == self.total {
                (self.emit)(Progress {
                    completed: done,
                    total: self.total,
                    elapsed: self.start.elapsed().as_secs_f64(),
                    file: file.into(),
                });
                *last = Instant::now();
            }
        }
    }
}

pub(crate) fn thread_count() -> usize {
    std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(2)
        .clamp(1, 16)
}
// 해제할 때마다 스레드 풀을 새로 만들지 않고 한 번만 초기화해 작업 시작 지연을 줄입니다.
pub(crate) fn ensure_rayon_pool() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rayon::ThreadPoolBuilder::new()
            .thread_name(|index| format!("dalzip-extract-{index}"))
            .num_threads(thread_count())
            .build_global();
    });
}

// 두 운영체제에서 같은 이름으로 해석되는 경로와 ZIP 경로 탈출을 사전에 차단합니다.
pub(crate) fn safe_name(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("절대 경로는 해제할 수 없습니다: {name}"));
    }
    let mut path = PathBuf::new();
    for part in normalized.trim_end_matches('/').split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with([' ', '.'])
            || part.chars().any(|c| c < ' ' || ":<>\"|?*".contains(c))
        {
            return Err(format!("안전하지 않은 파일 경로: {name}"));
        }
        let base = part.split('.').next().unwrap_or("").to_uppercase();
        if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str())
            || ((base.starts_with("COM") || base.starts_with("LPT"))
                && base.chars().count() == 4
                && "123456789¹²³".contains(base.chars().last().unwrap()))
        {
            return Err(format!("예약된 파일 이름: {name}"));
        }
        path.push(part);
    }
    if path.as_os_str().is_empty() {
        return Err("빈 파일 경로입니다.".into());
    }
    Ok(path)
}
fn key(path: &Path) -> String {
    path.to_string_lossy()
        .nfc()
        .collect::<String>()
        .to_lowercase()
}
pub(crate) fn validate_paths(entries: &[(PathBuf, bool)]) -> Result<()> {
    let mut known = HashMap::new();
    for (path, dir) in entries {
        if known.insert(key(path), *dir).is_some() {
            return Err(format!(
                "중복되거나 대소문자/유니코드가 충돌하는 이름: {}",
                path.display()
            ));
        }
    }
    for (path, _) in entries {
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            if known.get(&key(parent)) == Some(&false) {
                return Err(format!(
                    "파일과 폴더 경로가 충돌합니다: {}",
                    parent.display()
                ));
            }
        }
    }
    Ok(())
}
fn open(path: &Path) -> Result<ZipArchive<crate::zip_reader::ZipReader>> {
    ZipArchive::new(crate::zip_reader::ZipReader::open(path).map_err(err)?).map_err(err)
}
// "이름 압축 풀기" 폴더와 메뉴 제목에 사용할 이름입니다. 복합 확장자도 한 번에 제거합니다.
pub(crate) fn archive_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut candidate = path
        .file_stem()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    for suffix in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if name.len() > suffix.len() {
            if let Some(tail) = name.get(name.len() - suffix.len()..) {
                if tail.eq_ignore_ascii_case(suffix) {
                    candidate = name[..name.len() - suffix.len()].to_owned();
                    break;
                }
            }
        }
    }
    if candidate.is_empty() || safe_name(&candidate).is_err() {
        "Archive".into()
    } else {
        candidate
    }
}
fn move_into_place(staging: &Path, parent: &Path) -> Result<()> {
    let mut names = Vec::new();
    for item in fs::read_dir(staging).map_err(err)? {
        names.push(item.map_err(err)?.file_name());
    }
    // 기존 항목은 덮어쓰지 않습니다. 하나라도 겹치면 아무것도 옮기지 않습니다.
    for name in &names {
        if fs::symlink_metadata(parent.join(name)).is_ok() {
            return Err(format!(
                "같은 이름의 항목이 이미 있습니다: {}. 기존 항목은 덮어쓰지 않습니다.",
                name.to_string_lossy()
            ));
        }
    }
    let mut moved: Vec<&std::ffi::OsString> = Vec::new();
    for name in &names {
        if let Err(error) = rename_noreplace(&staging.join(name), &parent.join(name)) {
            for done in moved.iter().rev() {
                let _ = fs::rename(parent.join(done), staging.join(done));
            }
            if is_exists_error(&error) {
                return Err(format!(
                    "같은 이름의 항목이 이미 있습니다: {}. 기존 항목은 덮어쓰지 않습니다.",
                    name.to_string_lossy()
                ));
            }
            return Err(format!(
                "압축을 푼 항목을 대상 폴더로 옮기지 못했습니다: {error}"
            ));
        }
        moved.push(name);
    }
    Ok(())
}
pub(crate) fn publish(
    staging: tempfile::TempDir,
    parent: &Path,
    placement: Placement,
    folder_name: &str,
) -> Result<PathBuf> {
    match placement {
        Placement::Separate => Ok(staging.keep()),
        Placement::Named => {
            // 같은 이름의 폴더가 있으면 덮어쓰지 않고 '이름 (2)', '이름 (3)' 순서로 새 폴더를 만듭니다.
            let staged = staging.keep();
            let mut counter = 1u32;
            loop {
                let destination = if counter == 1 {
                    parent.join(folder_name)
                } else {
                    parent.join(format!("{folder_name} ({counter})"))
                };
                match rename_noreplace(&staged, &destination) {
                    Ok(()) => return Ok(destination),
                    Err(error) if is_exists_error(&error) && counter < 10_000 => {
                        counter += 1;
                    }
                    Err(error) => {
                        let _ = fs::remove_dir_all(&staged);
                        if is_exists_error(&error) {
                            return Err(format!("같은 이름의 폴더가 너무 많습니다: {folder_name}"));
                        }
                        return Err(format!("새 폴더에 압축을 풀지 못했습니다: {error}"));
                    }
                }
            }
        }
        Placement::Here => {
            move_into_place(staging.path(), parent)?;
            Ok(parent.to_path_buf())
        }
    }
}
fn decode_legacy(raw: &[u8], encoding: &'static encoding_rs::Encoding) -> String {
    encoding.decode_without_bom_handling(raw).0.into_owned()
}
fn decode_legacy_strict(raw: &[u8], encoding: &'static encoding_rs::Encoding) -> Option<String> {
    encoding
        .decode_without_bom_handling_and_without_replacement(raw)
        .map(|value| value.into_owned())
}
fn script_score(text: &str, encoding: NameEncoding) -> i64 {
    text.chars()
        .map(|c| {
            let hangul = matches!(c, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}');
            let hiragana = matches!(c, '\u{3040}'..='\u{309F}');
            let katakana = matches!(c, '\u{30A0}'..='\u{30FF}');
            let halfwidth = matches!(c, '\u{FF61}'..='\u{FF9F}');
            let cjk = matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}');
            match encoding {
                NameEncoding::Cp949 => {
                    if hangul { 4 } else if hiragana || katakana { -2 } else if halfwidth { -1 } else if cjk { 1 } else { 0 }
                }
                NameEncoding::ShiftJis => {
                    if hiragana || katakana { 4 } else if halfwidth || cjk { 1 } else if hangul { -2 } else { 0 }
                }
                NameEncoding::Auto => 0,
            }
        })
        .sum()
}
#[derive(Clone, Copy)]
struct ZipNameContext {
    requested: NameEncoding,
    auto: NameEncoding,
}
impl ZipNameContext {
    fn detect(
        zip: &mut ZipArchive<crate::zip_reader::ZipReader>,
        requested: NameEncoding,
    ) -> Result<Self> {
        let mut cp_score = 0i64;
        let mut sj_score = 0i64;
        for index in 0..zip.len() {
            let file = zip.by_index_raw(index).map_err(err)?;
            let raw = file.name_raw();
            if raw.is_ascii() || file.name() == String::from_utf8_lossy(raw) {
                continue;
            }
            if std::str::from_utf8(raw).is_ok() {
                continue;
            }
            if let Some(text) = decode_legacy_strict(raw, encoding_rs::EUC_KR) {
                cp_score += script_score(&text, NameEncoding::Cp949);
            }
            if let Some(text) = decode_legacy_strict(raw, encoding_rs::SHIFT_JIS) {
                sj_score += script_score(&text, NameEncoding::ShiftJis);
            }
        }
        let auto = if sj_score > cp_score {
            NameEncoding::ShiftJis
        } else {
            NameEncoding::Cp949
        };
        Ok(Self { requested, auto })
    }
    fn decode(&self, raw: &[u8], decoded: &str) -> String {
        if raw.is_ascii() || decoded == String::from_utf8_lossy(raw) {
            return decoded.to_owned();
        }
        match self.requested {
            NameEncoding::Cp949 => decode_legacy(raw, encoding_rs::EUC_KR),
            NameEncoding::ShiftJis => decode_legacy(raw, encoding_rs::SHIFT_JIS),
            NameEncoding::Auto => {
                if let Ok(text) = std::str::from_utf8(raw) {
                    return text.to_owned();
                }
                match self.auto {
                    NameEncoding::Cp949 => decode_legacy(raw, encoding_rs::EUC_KR),
                    NameEncoding::ShiftJis => decode_legacy(raw, encoding_rs::SHIFT_JIS),
                    NameEncoding::Auto => decoded.to_owned(),
                }
            }
        }
    }
}
pub fn inspect(path: &Path) -> Result<Info> {
    inspect_with_encoding(path, NameEncoding::Auto)
}
pub fn inspect_with_encoding(path: &Path, encoding: NameEncoding) -> Result<Info> {
    let mut zip = open(path)?;
    if zip.len() > MAX_ENTRIES {
        return Err("ZIP 항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
    }
    let names = ZipNameContext::detect(&mut zip, encoding)?;
    let mut entries = Vec::with_capacity(zip.len());
    let mut total = 0u64;
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(err)?;
        let name = names.decode(file.name_raw(), file.name());
        total = total.checked_add(file.size()).ok_or("전체 크기 오버플로")?;
        entries.push(Entry {
            directory: name.ends_with('/') || file.is_dir(),
            name,
            size: file.size(),
            compressed: file.compressed_size(),
            encrypted: file.encrypted(),
        });
    }
    Ok(Info {
        format: "ZIP".into(),
        size_known: true,
        path: path.to_string_lossy().into(),
        entries,
        total_size: total,
        archive_size: fs::metadata(path).map_err(err)?.len(),
    })
}

struct ZipExtractEntry {
    index: usize,
    relative: PathBuf,
    directory: bool,
    size: u64,
}
pub fn extract(
    path: &Path,
    destination: &Path,
    password: Option<&str>,
    limit: u64,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
    placement: Placement,
) -> Result<Outcome> {
    extract_with_options(
        path,
        destination,
        password,
        limit,
        cancel,
        emit,
        placement,
        ExtractOptions::default(),
    )
}
#[allow(clippy::too_many_arguments)]
pub fn extract_with_options(
    path: &Path,
    destination: &Path,
    password: Option<&str>,
    limit: u64,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
    placement: Placement,
    options: ExtractOptions<'_>,
) -> Result<Outcome> {
    let started = Instant::now();
    let password = password.filter(|value| !value.is_empty());
    let mut zip = open(path)?;
    if zip.len() > MAX_ENTRIES {
        return Err("ZIP 항목 수가 안전 한도를 초과했습니다.".into());
    }
    let names = ZipNameContext::detect(&mut zip, options.encoding)?;
    if let Some(selected) = options.selected {
        if selected.is_empty() || selected.iter().any(|index| *index >= zip.len()) {
            return Err("선택한 항목이 올바르지 않습니다.".into());
        }
    }
    let mut entries: Vec<ZipExtractEntry> = Vec::with_capacity(zip.len());
    let mut total = 0u64;
    let mut encrypted = false;
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("작업을 취소했습니다.".into());
        }
        if let Some(selected) = options.selected {
            if !selected.contains(&i) {
                continue;
            }
        }
        let file = zip.by_index_raw(i).map_err(err)?;
        let name = names.decode(file.name_raw(), file.name());
        encrypted |= file.encrypted();
        let mode = file.unix_mode().unwrap_or(0) & 0o170000;
        if file.is_symlink() || ![0, 0o100000, 0o040000].contains(&mode) {
            return Err(format!("링크/특수 파일은 해제하지 않습니다: {name}"));
        }
        total = total.checked_add(file.size()).ok_or("전체 크기 오버플로")?;
        if total > limit {
            return Err(
                "예상 해제 크기가 설정된 한도를 초과합니다. 설정에서 한도를 확인하세요.".into(),
            );
        }
        entries.push(ZipExtractEntry {
            index: i,
            relative: safe_name(&name)?,
            directory: name.ends_with('/') || file.is_dir(),
            size: file.size(),
        });
    }
    if options.selected.is_some() && entries.is_empty() {
        return Err("선택한 항목이 없습니다.".into());
    }
    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }
    let paths: Vec<(PathBuf, bool)> = entries
        .iter()
        .map(|entry| (entry.relative.clone(), entry.directory))
        .collect();
    validate_paths(&paths)?;
    let parent = destination.canonicalize().map_err(err)?;
    let stem = archive_stem(path);
    let prefix = format!(
        "{}-",
        stem.chars()
            .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .take(48)
            .collect::<String>()
    );
    // 독립된 새 폴더에서만 작업하므로 기존 파일/심볼릭 링크를 덮어쓰지 않습니다.
    let staging = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(&parent)
        .map_err(err)?;
    let directories: HashSet<PathBuf> = entries
        .iter()
        .map(|entry| {
            let out = staging.path().join(&entry.relative);
            if entry.directory {
                out
            } else {
                out.parent().unwrap().to_owned()
            }
        })
        .collect();
    for directory in directories {
        fs::create_dir_all(directory).map_err(err)?;
    }
    let task = Task::new(cancel, total, emit);
    ensure_rayon_pool();
    // 큰 파일을 먼저 시작해야 남은 파일이 다른 스레드에서 동시에 처리됩니다.
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(entries[index].size));
    order.par_iter().try_for_each_init(
        || (zip.clone(), vec![0u8; BUFFER]),
        |(reader, buffer), &i| -> Result<()> {
            let entry = &entries[i];
            let relative = &entry.relative;
            task.check()?;
            if entry.directory {
                return Ok(());
            }
            let mut input = if let Some(pw) = password {
                reader.by_index_decrypt(entry.index, pw.as_bytes())
            } else {
                reader.by_index(entry.index)
            }
            .map_err(|error| zip_entry_error(relative, error))?;
            let out = create_output_file(&staging.path().join(relative)).map_err(err)?;
            let mut out = out;
            let mut written = 0u64;
            let label = relative.to_string_lossy();
            loop {
                task.check()?;
                let count = input
                    .read(buffer)
                    .map_err(|error| zip_read_error(relative, error))?;
                if count == 0 {
                    break;
                }
                written += count as u64;
                if written > entry.size {
                    return Err("실제 해제 크기가 ZIP 메타데이터를 초과했습니다.".into());
                }
                out.write_all(&buffer[..count]).map_err(err)?;
                task.advance(count as u64, &label);
            }
            if written != entry.size {
                return Err(format!(
                    "파일 크기가 일치하지 않습니다: {}",
                    relative.display()
                ));
            }
            out.flush().map_err(err)?;
            Ok(())
        },
    )?;
    task.check()?;
    let result = publish(staging, &parent, placement, &stem)?;
    Ok(Outcome {
        warning: None,
        path: result.to_string_lossy().into(),
        bytes: total,
        seconds: started.elapsed().as_secs_f64(),
        files: entries.iter().filter(|entry| !entry.directory).count(),
        parts: 1,
    })
}

pub(crate) fn verify_zip(
    path: &Path,
    password: Option<&str>,
    limit: u64,
    encoding: NameEncoding,
) -> Result<(usize, u64, Vec<VerifyIssue>)> {
    let mut zip = open(path)?;
    if zip.len() > MAX_ENTRIES {
        return Err("ZIP 항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
    }
    let names = ZipNameContext::detect(&mut zip, encoding)?;
    let mut metadata = Vec::with_capacity(zip.len());
    let mut encrypted = false;
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index).map_err(err)?;
        let name = names.decode(file.name_raw(), file.name());
        let directory = name.ends_with('/') || file.is_dir();
        let mode = file.unix_mode().unwrap_or(0) & 0o170000;
        if !directory && (file.is_symlink() || ![0, 0o100000, 0o040000].contains(&mode)) {
            return Err(format!("링크/특수 파일은 검사하지 않습니다: {name}"));
        }
        encrypted |= file.encrypted();
        metadata.push((name, directory, file.size()));
    }
    if encrypted && password.is_none() {
        return Err(PASSWORD_REQUIRED.into());
    }
    let mut issues = Vec::new();
    let mut checked_files = 0usize;
    let mut checked_bytes = 0u64;
    let mut buffer = vec![0u8; BUFFER];
    for (index, (name, directory, size)) in metadata.iter().enumerate() {
        if *directory {
            continue;
        }
        checked_files += 1;
        let mut input = match if let Some(value) = password {
            zip.by_index_decrypt(index, value.as_bytes())
        } else {
            zip.by_index(index)
        } {
            Ok(input) => input,
            Err(error) => {
                let message = zip_verify_error(error);
                if message == PASSWORD_INCORRECT {
                    return Err(message);
                }
                issues.push(VerifyIssue {
                    name: name.clone(),
                    error: message,
                });
                continue;
            }
        };
        let mut written = 0u64;
        let mut failure = None;
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    written = written.saturating_add(count as u64);
                    checked_bytes = checked_bytes.saturating_add(count as u64);
                    if checked_bytes > limit || written > *size {
                        return Err("검사 중 해제 크기가 설정된 한도를 초과했습니다.".into());
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("authentication code")
                        || message.contains("Invalid password")
                        || message.contains("provided password is incorrect")
                    {
                        return Err(PASSWORD_INCORRECT.into());
                    }
                    failure = Some(message);
                    break;
                }
            }
        }
        if let Some(error) = failure {
            issues.push(VerifyIssue {
                name: name.clone(),
                error,
            });
        } else if written != *size {
            issues.push(VerifyIssue {
                name: name.clone(),
                error: "파일 크기가 ZIP 메타데이터와 일치하지 않습니다.".into(),
            });
        }
    }
    Ok((checked_files, checked_bytes, issues))
}
fn zip_verify_error(error: zip::result::ZipError) -> String {
    match error {
        zip::result::ZipError::InvalidPassword => PASSWORD_INCORRECT.into(),
        other => other.to_string(),
    }
}
fn create_output_file(path: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        options.custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    options.open(path)
}
fn zip_entry_error(relative: &Path, error: zip::result::ZipError) -> String {
    match error {
        zip::result::ZipError::InvalidPassword => PASSWORD_INCORRECT.into(),
        other => format!("{}: {other}", relative.display()),
    }
}
fn zip_read_error(relative: &Path, error: std::io::Error) -> String {
    let message = error.to_string();
    if message.contains("authentication code")
        || message.contains("Invalid password")
        || message.contains("provided password is incorrect")
    {
        PASSWORD_INCORRECT.into()
    } else {
        format!("무결성 확인 실패 · {}: {error}", relative.display())
    }
}
pub fn create(
    sources: &[PathBuf],
    output: &Path,
    level: i64,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome> {
    create_as(
        sources,
        output,
        CreateOptions {
            level,
            ..Default::default()
        },
        cancel,
        emit,
    )
}
pub fn create_as(
    sources: &[PathBuf],
    output: &Path,
    options: CreateOptions<'_>,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome> {
    let started = Instant::now();
    let level = options.level;
    let format = options.format;
    let password = options.password.filter(|value| !value.is_empty());
    let zip_crypto = options.zip_crypto && password.is_some() && format == "zip";
    let encrypt_header = options.encrypt_header && password.is_some() && format == "7z";
    let zip_zstd = options.zip_zstd && format == "zip";
    let split_size = options.split_size;
    if !output
        .to_string_lossy()
        .to_lowercase()
        .ends_with(&format!(".{format}"))
    {
        return Err(format!(
            "저장 파일 이름은 .{format} 확장자로 끝나야 합니다."
        ));
    }
    if !["zip", "7z", "tar.gz", "tar.zst", "tar.xz", "tar.bz2"].contains(&format) {
        return Err("지원하지 않는 출력 형식입니다.".into());
    }
    if password.is_some() && format != "zip" && format != "7z" {
        return Err("선택한 형식은 암호를 지원하지 않습니다. ZIP 또는 7Z를 선택하세요.".into());
    }
    if sources.is_empty() {
        return Err("압축할 파일을 선택하세요.".into());
    }
    if ![0, 1, 6, 9].contains(&level) {
        return Err("지원하지 않는 압축 수준입니다.".into());
    }
    if split_size.is_some_and(|size| size < crate::split::MIN_SPLIT_SIZE) {
        return Err(format!(
            "분할 크기는 최소 {} KiB 이상이어야 합니다.",
            crate::split::MIN_SPLIT_SIZE / 1024
        ));
    }
    let parent = output
        .parent()
        .ok_or("출력 폴더가 없습니다.")?
        .canonicalize()
        .map_err(err)?;
    let output = parent.join(output.file_name().ok_or("출력 파일 이름이 없습니다.")?);
    if output.exists() {
        return Err("같은 이름의 파일이 있습니다. 다른 이름을 선택하세요.".into());
    }
    if split_size.is_some() && crate::split::part_path(&output, 1).exists() {
        return Err("같은 이름의 분할 파일이 이미 있습니다. 다른 이름을 선택하세요.".into());
    }
    let mut items: Vec<Item> = Vec::new();
    let mut paths = Vec::new();
    let mut total = 0u64;
    for source in sources {
        if fs::symlink_metadata(source)
            .map_err(err)?
            .file_type()
            .is_symlink()
        {
            return Err("심볼릭 링크는 압축하지 않습니다.".into());
        }
        let source = source.canonicalize().map_err(err)?;
        if output.starts_with(&source) {
            return Err("압축 대상 폴더 밖에 ZIP 파일을 저장하세요.".into());
        }
        let base = source
            .parent()
            .ok_or("파일 시스템 루트는 압축할 수 없습니다.")?;
        for item in walkdir::WalkDir::new(&source).follow_links(false) {
            if cancel.load(Ordering::Relaxed) {
                return Err("작업을 취소했습니다.".into());
            }
            let item = item.map_err(err)?;
            if !item.file_type().is_file() && !item.file_type().is_dir() {
                return Err(format!(
                    "링크/특수 파일은 압축하지 않습니다: {}",
                    item.path().display()
                ));
            }
            let relative = item.path().strip_prefix(base).map_err(err)?;
            let name = relative
                .to_str()
                .ok_or("UTF-8로 표현할 수 없는 파일 이름입니다.")?
                .replace('\\', "/");
            let path = safe_name(&name)?;
            let metadata = item.metadata().map_err(err)?;
            let size = if item.file_type().is_file() {
                metadata.len()
            } else {
                0
            };
            total = total.checked_add(size).ok_or("전체 크기 오버플로")?;
            paths.push((path, item.file_type().is_dir()));
            items.push(Item {
                path: item.path().to_owned(),
                name,
                directory: item.file_type().is_dir(),
                size,
                modified: metadata.modified().ok(),
            });
            if items.len() > MAX_ENTRIES {
                return Err("항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
            }
        }
    }
    validate_paths(&paths)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&parent).map_err(err)?;
    let task = Task::new(cancel, total, emit);
    if format != "zip" {
        crate::formats::write_archive(
            tmp.as_file_mut(),
            &items,
            format,
            level,
            &task,
            password,
            encrypt_header,
        )?;
    } else if parallel_single_file(&items, level, zip_crypto, zip_zstd).is_some() {
        write_zip_single_parallel(&items, &mut tmp, level, &task, false, password)?;
    } else if compression_workers(&items, level, password, zip_crypto) > 1 {
        write_zip_parallel(
            &items, &parent, &mut tmp, level, password, zip_zstd, &task, cancel,
        )?;
    } else {
        let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, tmp.as_file_mut()));
        let mut buffer = vec![0u8; BUFFER];
        for item in &items {
            task.check()?;
            verify_source(item)?;
            if item.directory {
                writer
                    .add_directory(
                        &item.name,
                        zip_options(None, level, password, zip_crypto, zip_zstd),
                    )
                    .map_err(err)?;
                continue;
            }
            writer
                .start_file(
                    item.name.as_str(),
                    zip_options(Some(&item.path), level, password, zip_crypto, zip_zstd)
                        .large_file(item.size >= u32::MAX as u64),
                )
                .map_err(err)?;
            let mut input = File::open(&item.path).map_err(err)?;
            let mut read = 0u64;
            loop {
                task.check()?;
                let count = input.read(&mut buffer).map_err(err)?;
                if count == 0 {
                    break;
                }
                read += count as u64;
                if read > item.size {
                    return Err(format!("압축 중 원본 크기가 변경되었습니다: {}", item.name));
                }
                writer.write_all(&buffer[..count]).map_err(err)?;
                task.advance(count as u64, &item.name);
            }
            if read != item.size {
                return Err(format!("압축 중 원본 크기가 변경되었습니다: {}", item.name));
            }
            verify_source(item)?;
        }
        writer.finish().map_err(err)?.flush().map_err(err)?;
    }
    task.check()?;
    tmp.as_file().sync_all().map_err(err)?;
    let (path, parts) = if let Some(split_size) = split_size {
        let paths = crate::split::split_file(tmp.as_file_mut(), &output, split_size, cancel)?;
        let first = paths
            .first()
            .ok_or("분할 파일을 만들지 못했습니다.")?
            .to_string_lossy()
            .into_owned();
        (first, paths.len())
    } else {
        tmp.persist_noclobber(&output).map_err(err)?;
        (output.to_string_lossy().into_owned(), 1)
    };
    Ok(Outcome {
        warning: None,
        path,
        bytes: total,
        seconds: started.elapsed().as_secs_f64(),
        files: items.iter().filter(|item| !item.directory).count(),
        parts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    fn fixture(path: &Path, names: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, data) in names {
            zip.start_file(
                *name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    #[test]
    fn blocks_unsafe_paths() {
        for name in [
            "../escape",
            "/etc/passwd",
            "C:\\bad",
            "a\\..\\b",
            "a/./b",
            "NUL.txt",
            "a:stream",
            "a./b",
            "a//b",
            "CONIN$",
        ] {
            assert!(safe_name(name).is_err(), "{name}");
        }
        assert!(safe_name("한글/파일.txt").is_ok());
    }
    #[test]
    fn round_trip_and_no_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("원본");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("한글.txt"), "달베어 ZIP\n".repeat(10000)).unwrap();
        fs::create_dir(source.join("빈 폴더")).unwrap();
        let zip = tmp.path().join("test.zip");
        let cancel = AtomicBool::new(false);
        create(std::slice::from_ref(&source), &zip, 1, &cancel, &|_| {}).unwrap();
        assert!(create(std::slice::from_ref(&source), &zip, 1, &cancel, &|_| {}).is_err());
        let out = extract(
            &zip,
            tmp.path(),
            None,
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(source.join("한글.txt")).unwrap(),
            fs::read(Path::new(&out.path).join("원본/한글.txt")).unwrap()
        );
        assert!(Path::new(&out.path).join("원본/빈 폴더").is_dir());
    }
    #[test]
    fn parallel_zip_preserves_order_and_stores_precompressed_files() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src");
        fs::create_dir_all(source.join("docs")).unwrap();
        fs::write(source.join("docs/가.txt"), "달베어 ".repeat(5000)).unwrap();
        fs::write(source.join("docs/나.txt"), "DalZip ".repeat(5000)).unwrap();
        fs::write(source.join("photo.JPG"), vec![7u8; 64 * 1024]).unwrap();
        let zip = tmp.path().join("out.zip");
        let cancel = AtomicBool::new(false);
        let outcome = create(std::slice::from_ref(&source), &zip, 1, &cancel, &|_| {}).unwrap();
        assert_eq!(outcome.files, 3);
        // 원본 순회 순서와 이름을 그대로 유지합니다. 폴더 항목은 ZIP 규칙대로 '/'로 끝납니다.
        let expected: Vec<String> = walkdir::WalkDir::new(&source)
            .into_iter()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry
                    .path()
                    .strip_prefix(source.parent().unwrap())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if entry.file_type().is_dir() {
                    format!("{name}/")
                } else {
                    name
                }
            })
            .collect();
        let info = inspect(&zip).unwrap();
        let actual: Vec<String> = info
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(actual, expected);
        // 이미 압축된 형식은 저장, 텍스트는 deflate로 기록합니다.
        let mut archive = open(&zip).unwrap();
        assert_eq!(
            archive.by_name("src/photo.JPG").unwrap().compression(),
            zip::CompressionMethod::Stored
        );
        assert_eq!(
            archive.by_name("src/docs/가.txt").unwrap().compression(),
            zip::CompressionMethod::Deflated
        );
        let out = extract(
            &zip,
            tmp.path(),
            None,
            1 << 24,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        let root = Path::new(&out.path);
        assert_eq!(
            fs::read(root.join("src/docs/가.txt")).unwrap(),
            "달베어 ".repeat(5000).as_bytes()
        );
        assert_eq!(
            fs::read(root.join("src/docs/나.txt")).unwrap(),
            "DalZip ".repeat(5000).as_bytes()
        );
        assert_eq!(
            fs::read(root.join("src/photo.JPG")).unwrap().len(),
            64 * 1024
        );
    }
    #[test]
    fn parallel_single_file_zip_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("큰 폴더");
        fs::create_dir(&folder).unwrap();
        let source = folder.join("큰 파일.bin");
        let mut data = vec![0u8; 9 * 1024 * 1024 + 123];
        for (index, block) in data.chunks_mut(4096).enumerate() {
            let seed = (index as u8).wrapping_mul(31);
            for (offset, byte) in block.iter_mut().enumerate() {
                *byte = seed
                    .wrapping_add(offset as u8)
                    .rotate_left((index % 7) as u32);
            }
        }
        fs::write(&source, &data).unwrap();
        let cancel = AtomicBool::new(false);
        // 폴더 선택(디렉터리 항목 포함)과 파일 단독 선택 모두 병렬 경로를 사용합니다.
        for (index, selected) in [folder.clone(), source.clone()].into_iter().enumerate() {
            let zip = tmp.path().join(format!("big-{index}.zip"));
            let outcome =
                create(std::slice::from_ref(&selected), &zip, 1, &cancel, &|_| {}).unwrap();
            assert_eq!(outcome.files, 1);
            let out = extract(
                &zip,
                tmp.path(),
                None,
                1 << 30,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .unwrap();
            let extracted = Path::new(&out.path).join(if index == 0 {
                "큰 폴더/큰 파일.bin"
            } else {
                "큰 파일.bin"
            });
            assert_eq!(fs::read(extracted).unwrap(), data);
            let info = inspect(&zip).unwrap();
            let entry = info.entries.iter().find(|entry| !entry.directory).unwrap();
            assert_eq!(entry.size, data.len() as u64);
            assert!(info.entries.iter().any(|entry| !entry.directory));
        }
    }
    #[test]
    fn parallel_cancel_cleans_worker_and_output_files() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src");
        fs::create_dir(&source).unwrap();
        for i in 0..4u8 {
            fs::write(source.join(format!("{i}.bin")), vec![i; BUFFER * 4]).unwrap();
        }
        let zip = tmp.path().join("cancel-parallel.zip");
        let cancel = AtomicBool::new(false);
        let cancel_on_progress = |_: Progress| cancel.store(true, Ordering::Relaxed);
        assert!(create(
            std::slice::from_ref(&source),
            &zip,
            1,
            &cancel,
            &cancel_on_progress
        )
        .is_err());
        assert!(!zip.exists());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
    #[test]
    fn archive_stem_handles_compound_suffixes_and_reserved_names() {
        assert_eq!(archive_stem(Path::new("/tmp/보고서.tar.gz")), "보고서");
        assert_eq!(archive_stem(Path::new("/tmp/사진.7z")), "사진");
        #[cfg(windows)]
        assert_eq!(archive_stem(Path::new("C:\\temp\\사진.7z")), "사진");
        assert_eq!(archive_stem(Path::new("x.TGZ")), "x");
        assert_eq!(archive_stem(Path::new("data.tar.zst")), "data");
        assert_eq!(archive_stem(Path::new("CON.zip")), "Archive");
    }
    #[test]
    fn extract_here_publishes_into_existing_folder_without_overwrite() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), b"hello").unwrap();
        fs::write(source.join("b.txt"), b"world").unwrap();
        let target = tempfile::tempdir().unwrap();
        let zip = target.path().join("out.zip");
        let cancel = AtomicBool::new(false);
        create(std::slice::from_ref(&source), &zip, 1, &cancel, &|_| {}).unwrap();
        let out = extract(
            &zip,
            target.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Here,
        )
        .unwrap();
        assert_eq!(Path::new(&out.path), target.path().canonicalize().unwrap());
        assert_eq!(
            fs::read(target.path().join("source/a.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(
            fs::read(target.path().join("source/b.txt")).unwrap(),
            b"world"
        );
        // 같은 이름이 이미 있으면 기존 항목을 건드리지 않고 실패합니다.
        fs::write(target.path().join("source/a.txt"), b"keep").unwrap();
        assert!(extract(
            &zip,
            target.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Here,
        )
        .is_err());
        assert_eq!(
            fs::read(target.path().join("source/a.txt")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read_dir(target.path()).unwrap().count(), 2);
    }
    #[test]
    fn extract_named_publishes_into_archive_named_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("file.txt");
        fs::write(&source, b"payload").unwrap();
        let zip = tmp.path().join("보고서.zip");
        let cancel = AtomicBool::new(false);
        create(std::slice::from_ref(&source), &zip, 1, &cancel, &|_| {}).unwrap();
        let out = extract(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Named,
        )
        .unwrap();
        let expected = tmp.path().canonicalize().unwrap().join("보고서");
        assert_eq!(Path::new(&out.path), expected);
        assert_eq!(fs::read(expected.join("file.txt")).unwrap(), b"payload");
        // 같은 이름의 폴더가 있으면 덮어쓰지 않고 '보고서 (2)' 폴더에 해제합니다.
        let second = extract(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Named,
        )
        .unwrap();
        let second_path = Path::new(&second.path);
        assert_eq!(
            second_path.file_name().unwrap(),
            std::ffi::OsStr::new("보고서 (2)")
        );
        assert_eq!(fs::read(second_path.join("file.txt")).unwrap(), b"payload");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
    }
    #[test]
    fn rename_noreplace_keeps_existing_target() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let to = tmp.path().join("to");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"existing").unwrap();
        let error = rename_noreplace(&from, &to).unwrap_err();
        assert!(is_exists_error(&error));
        assert_eq!(fs::read(&from).unwrap(), b"new");
        assert_eq!(fs::read(&to).unwrap(), b"existing");
        assert!(rename_noreplace(&from, &tmp.path().join("moved")).is_ok());
        assert_eq!(fs::read(tmp.path().join("moved")).unwrap(), b"new");
    }
    #[test]
    fn verify_source_detects_content_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("data.bin");
        fs::write(&source, b"original").unwrap();
        let metadata = fs::metadata(&source).unwrap();
        let item = Item {
            path: source.clone(),
            name: "data.bin".into(),
            directory: false,
            size: metadata.len(),
            modified: metadata.modified().ok(),
        };
        verify_source(&item).unwrap();
        // 크기는 같아도 수정 시각이 바뀌면 원본 변경으로 거부합니다.
        fs::write(&source, b"changed!").unwrap();
        File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(946_684_800))
            .unwrap();
        assert!(verify_source(&item).is_err());
        let directory = Item {
            path: tmp.path().to_owned(),
            name: "folder".into(),
            directory: true,
            size: 0,
            modified: None,
        };
        verify_source(&directory).unwrap();
    }
    #[test]
    fn parallel_single_file_aes_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("암호 큰 파일.bin");
        let mut data = vec![0u8; 9 * 1024 * 1024 + 77];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (((index as u32).wrapping_mul(2_654_435_761) >> 24) as u8) ^ (index / 11) as u8;
        }
        fs::write(&source, &data).unwrap();
        let zip = tmp.path().join("aes-big.zip");
        let cancel = AtomicBool::new(false);
        let outcome = create_as(
            std::slice::from_ref(&source),
            &zip,
            CreateOptions {
                level: 1,
                format: "zip",
                password: Some("달베어-암호"),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(outcome.files, 1);
        assert_eq!(
            extract(
                &zip,
                tmp.path(),
                None,
                1 << 30,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .err()
            .unwrap(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            extract(
                &zip,
                tmp.path(),
                Some("틀린암호"),
                1 << 30,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .err()
            .unwrap(),
            PASSWORD_INCORRECT
        );
        let out = extract(
            &zip,
            tmp.path(),
            Some("달베어-암호"),
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("암호 큰 파일.bin")).unwrap(),
            data
        );
        let bytes = fs::read(&zip).unwrap();
        let central = bytes
            .windows(4)
            .position(|window| window == 0x0201_4b50u32.to_le_bytes())
            .unwrap();
        assert_eq!(
            u16::from_le_bytes([bytes[central + 10], bytes[central + 11]]),
            99
        );
        assert_eq!(
            u16::from_le_bytes([bytes[central + 6], bytes[central + 7]]),
            51
        );
        assert!(bytes
            .windows(11)
            .any(|window| window
                == [0x01, 0x99, 0x07, 0x00, 0x02, 0x00, 0x41, 0x45, 0x03, 0x08, 0x00]));
        let info = inspect(&zip).unwrap();
        assert!(info.entries.iter().any(|entry| entry.encrypted));
    }
    #[test]
    fn parallel_single_file_aes_zip64_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("암호 폴더");
        fs::create_dir(&folder).unwrap();
        let source = folder.join("큰 파일.bin");
        let data: Vec<u8> = (0..(2 * 1024 * 1024 + 31))
            .map(|index| ((index as u32).wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        fs::write(&source, &data).unwrap();
        let metadata = fs::metadata(&source).unwrap();
        let items = vec![
            Item {
                path: folder.clone(),
                name: "암호 폴더".into(),
                directory: true,
                size: 0,
                modified: None,
            },
            Item {
                path: source.clone(),
                name: "암호 폴더/큰 파일.bin".into(),
                directory: false,
                size: metadata.len(),
                modified: metadata.modified().ok(),
            },
        ];
        let cancel = AtomicBool::new(false);
        let noop = |_: Progress| {};
        let task = Task::new(&cancel, metadata.len(), &noop);
        let mut tmp_file = tempfile::NamedTempFile::new_in(tmp.path()).unwrap();
        write_zip_single_parallel(&items, &mut tmp_file, 1, &task, true, Some("비번-test"))
            .unwrap();
        tmp_file.as_file().sync_all().unwrap();
        let zip = tmp.path().join("aes-zip64.zip");
        tmp_file.persist_noclobber(&zip).unwrap();
        let out = extract(
            &zip,
            tmp.path(),
            Some("비번-test"),
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("암호 폴더/큰 파일.bin")).unwrap(),
            data
        );
        assert_eq!(
            extract(
                &zip,
                tmp.path(),
                Some("틀린암호"),
                1 << 30,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .err()
            .unwrap(),
            PASSWORD_INCORRECT
        );
    }
    #[test]
    fn parallel_single_file_zip64_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("압축 폴더");
        fs::create_dir(&folder).unwrap();
        let source = folder.join("큰 파일.bin");
        let mut data = vec![0u8; 2 * 1024 * 1024 + 31];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (((index as u32).wrapping_mul(2_654_435_761) >> 24) as u8) ^ (index / 13) as u8;
        }
        fs::write(&source, &data).unwrap();
        let metadata = fs::metadata(&source).unwrap();
        let items = vec![
            Item {
                path: folder.clone(),
                name: "압축 폴더".into(),
                directory: true,
                size: 0,
                modified: None,
            },
            Item {
                path: source.clone(),
                name: "압축 폴더/큰 파일.bin".into(),
                directory: false,
                size: metadata.len(),
                modified: metadata.modified().ok(),
            },
        ];
        let cancel = AtomicBool::new(false);
        let noop = |_: Progress| {};
        let task = Task::new(&cancel, metadata.len(), &noop);
        let mut tmp_file = tempfile::NamedTempFile::new_in(tmp.path()).unwrap();
        write_zip_single_parallel(&items, &mut tmp_file, 1, &task, true, None).unwrap();
        tmp_file.as_file().sync_all().unwrap();
        let zip = tmp.path().join("zip64.zip");
        tmp_file.persist_noclobber(&zip).unwrap();
        if let Some(path) = std::env::var_os("DALZIP_ZIP64_TEST_OUTPUT") {
            fs::copy(&zip, path).unwrap();
        }
        let bytes = fs::read(&zip).unwrap();
        assert!(bytes.windows(4).any(|w| w == 0x0606_4b50u32.to_le_bytes()));
        assert!(bytes.windows(4).any(|w| w == 0x0706_4b50u32.to_le_bytes()));
        let out = extract(
            &zip,
            tmp.path(),
            None,
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("압축 폴더/큰 파일.bin")).unwrap(),
            data
        );
    }
    #[test]
    fn rejects_traversal_collisions_and_bombs_without_output() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("bad.zip");
        let cancel = AtomicBool::new(false);
        for names in [
            vec![("../escape", b"x".as_slice())],
            vec![("A.txt", b"x".as_slice()), ("a.txt", b"y".as_slice())],
            vec![("a", b"x".as_slice()), ("a/b", b"y".as_slice())],
        ] {
            fixture(&zip, &names);
            assert!(extract(
                &zip,
                tmp.path(),
                None,
                100,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .is_err());
        }
        fixture(&zip, &[("large", &[0; 101])]);
        assert!(extract(
            &zip,
            tmp.path(),
            None,
            100,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
    #[test]
    fn corrupt_crc_rolls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("bad.zip");
        fixture(&zip, &[("data", b"unique-payload")]);
        let mut bytes = fs::read(&zip).unwrap();
        let pos = bytes
            .windows(14)
            .position(|v| v == b"unique-payload")
            .unwrap();
        bytes[pos] ^= 1;
        fs::write(&zip, bytes).unwrap();
        assert!(extract(
            &zip,
            tmp.path(),
            None,
            100,
            &AtomicBool::new(false),
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
    #[test]
    fn cancellation_cleans_partial_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        fs::write(&file, [0; 1024]).unwrap();
        let cancelled = AtomicBool::new(true);
        assert!(create(&[file], &tmp.path().join("out.zip"), 1, &cancelled, &|_| {}).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
    #[cfg(unix)]
    #[test]
    fn refuses_source_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", tmp.path().join("link")).unwrap();
        assert!(create(
            &[tmp.path().join("link")],
            &tmp.path().join("out.zip"),
            1,
            &AtomicBool::new(false),
            &|_| {}
        )
        .is_err());
    }
    #[test]
    fn encrypted_zip_checks_password_and_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("encrypted.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options =
            SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "달베어-test");
        zip.start_file("secret.txt", options).unwrap();
        zip.write_all(b"verified secret").unwrap();
        zip.finish().unwrap();
        let cancel = AtomicBool::new(false);
        assert!(inspect(&path).unwrap().entries[0].encrypted);
        assert_eq!(
            extract(
                &path,
                tmp.path(),
                None,
                1000,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .err()
            .unwrap(),
            "PASSWORD_REQUIRED"
        );
        assert!(extract(
            &path,
            tmp.path(),
            Some("wrong"),
            1000,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        let out = extract(
            &path,
            tmp.path(),
            Some("달베어-test"),
            1000,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("secret.txt")).unwrap(),
            b"verified secret"
        );
    }
    #[test]
    fn mid_operation_cancel_removes_output() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("large.bin");
        fs::write(&source, vec![42; BUFFER * 3]).unwrap();
        let zip = tmp.path().join("cancel.zip");
        let cancel = AtomicBool::new(false);
        let cancel_on_progress = |_: Progress| cancel.store(true, Ordering::Relaxed);
        assert!(create(
            std::slice::from_ref(&source),
            &zip,
            1,
            &cancel,
            &cancel_on_progress
        )
        .is_err());
        assert!(!zip.exists());
        cancel.store(false, Ordering::Relaxed);
        create(&[source], &zip, 1, &cancel, &|_| {}).unwrap();
        assert!(extract(
            &zip,
            tmp.path(),
            None,
            1 << 30,
            &cancel,
            &cancel_on_progress,
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
    #[test]
    fn rejects_zip_symlink_and_unicode_alias() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("link.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        zip.add_symlink("link", "../outside", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        assert!(extract(
            &path,
            tmp.path(),
            None,
            1000,
            &AtomicBool::new(false),
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert!(validate_paths(&[
            (PathBuf::from("é.txt"), false),
            (PathBuf::from("e\u{301}.txt"), false)
        ])
        .is_err());
    }

    fn legacy_zip(path: &Path, raw_name: &[u8], data: &[u8]) {
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(data);
        let crc = hasher.finalize();
        let size = data.len() as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&crc.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(raw_name);
        bytes.extend_from_slice(data);
        let central_offset = bytes.len() as u32;
        let mut central = Vec::new();
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(raw_name);
        let central_size = central.len() as u32;
        bytes.extend_from_slice(&central);
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&central_size.to_le_bytes());
        bytes.extend_from_slice(&central_offset.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        fs::write(path, bytes).unwrap();
    }
    #[test]
    fn legacy_zip_names_auto_manual_and_utf8_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let korean = tmp.path().join("legacy-kr.zip");
        legacy_zip(
            &korean,
            &[0xC7, 0xD1, 0xB1, 0xDB, 0x2E, 0x74, 0x78, 0x74],
            b"korean",
        );
        let info = inspect_with_encoding(&korean, NameEncoding::Auto).unwrap();
        assert_eq!(info.entries[0].name, "한글.txt");
        let manual = inspect_with_encoding(&korean, NameEncoding::Cp949).unwrap();
        assert_eq!(manual.entries[0].name, "한글.txt");
        let out = extract_with_options(
            &korean,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Separate,
            ExtractOptions {
                encoding: NameEncoding::Cp949,
                selected: None,
            },
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("한글.txt")).unwrap(),
            b"korean"
        );
        let japanese = tmp.path().join("legacy-jp.zip");
        legacy_zip(
            &japanese,
            &[0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA, 0x2E, 0x74, 0x78, 0x74],
            b"japanese",
        );
        let info = inspect_with_encoding(&japanese, NameEncoding::Auto).unwrap();
        assert_eq!(info.entries[0].name, "日本語.txt");
        assert_ne!(
            inspect_with_encoding(&japanese, NameEncoding::Cp949)
                .unwrap()
                .entries[0]
                .name,
            "日本語.txt"
        );
        let source = tmp.path().join("한글.txt");
        fs::write(&source, b"utf8").unwrap();
        let utf = tmp.path().join("utf8.zip");
        create(&[source], &utf, 1, &cancel, &|_| {}).unwrap();
        let info = inspect_with_encoding(&utf, NameEncoding::Cp949).unwrap();
        assert_eq!(info.entries.last().unwrap().name, "한글.txt");
    }
    #[test]
    fn selected_extraction_extracts_only_checked_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("select");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), b"alpha").unwrap();
        fs::write(source.join("b.txt"), b"beta-data").unwrap();
        let zip = tmp.path().join("select.zip");
        let cancel = AtomicBool::new(false);
        create(&[source], &zip, 1, &cancel, &|_| {}).unwrap();
        let info = inspect(&zip).unwrap();
        let index = info
            .entries
            .iter()
            .position(|entry| entry.name == "select/b.txt")
            .unwrap();
        let selected: HashSet<usize> = [index].into_iter().collect();
        let out = extract_with_options(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Separate,
            ExtractOptions {
                encoding: NameEncoding::Auto,
                selected: Some(&selected),
            },
        )
        .unwrap();
        let root = Path::new(&out.path);
        assert_eq!(out.files, 1);
        assert_eq!(out.bytes, 9);
        assert!(root.join("select/b.txt").is_file());
        assert!(!root.join("select/a.txt").exists());
        let empty: HashSet<usize> = HashSet::new();
        assert!(extract_with_options(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Separate,
            ExtractOptions {
                encoding: NameEncoding::Auto,
                selected: Some(&empty),
            },
        )
        .is_err());
        let invalid: HashSet<usize> = [999].into_iter().collect();
        assert!(extract_with_options(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Separate,
            ExtractOptions {
                encoding: NameEncoding::Auto,
                selected: Some(&invalid),
            },
        )
        .is_err());
    }
    #[test]
    fn zip_zstd_and_split_volumes_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("zstd");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), "zstd 압축 데이터 ".repeat(2000)).unwrap();
        fs::write(source.join("b.txt"), "second zstd 데이터 ".repeat(2000)).unwrap();
        let zip = tmp.path().join("zstd.zip");
        let cancel = AtomicBool::new(false);
        create_as(
            &[source],
            &zip,
            CreateOptions {
                level: 1,
                format: "zip",
                zip_zstd: true,
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        let mut archive = open(&zip).unwrap();
        assert_eq!(
            archive.by_name("zstd/a.txt").unwrap().compression(),
            zip::CompressionMethod::Zstd
        );
        assert_eq!(
            archive.by_name("zstd/b.txt").unwrap().compression(),
            zip::CompressionMethod::Zstd
        );
        let out = extract(
            &zip,
            tmp.path(),
            None,
            1 << 24,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("zstd/a.txt")).unwrap(),
            "zstd 압축 데이터 ".repeat(2000).as_bytes()
        );
        let split_source = tmp.path().join("split.bin");
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let split_data: Vec<u8> = (0..400_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        fs::write(&split_source, &split_data).unwrap();
        let split_base = tmp.path().join("split.zip");
        let outcome = create_as(
            &[split_source],
            &split_base,
            CreateOptions {
                level: 1,
                format: "zip",
                split_size: Some(64 * 1024),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert!(outcome.parts >= 3);
        assert!(outcome.path.ends_with(".001"));
        assert!(!split_base.exists());
        assert!(crate::split::part_path(&split_base, 3).exists());
        let total_parts_size: u64 = (1..=outcome.parts)
            .map(|index| {
                fs::metadata(crate::split::part_path(&split_base, index as u32))
                    .unwrap()
                    .len()
            })
            .sum();
        let info = crate::formats::inspect(Path::new(&outcome.path), None, 1 << 24).unwrap();
        assert_eq!(info.entries.len(), 1);
        assert_eq!(info.archive_size, total_parts_size);
        let out = crate::formats::extract(
            Path::new(&outcome.path),
            tmp.path(),
            None,
            1 << 24,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("split.bin")).unwrap(),
            split_data
        );
        fs::remove_file(crate::split::part_path(&split_base, 2)).unwrap();
        assert!(
            crate::formats::inspect(Path::new(&outcome.path), None, 1 << 24)
                .err()
                .unwrap()
                .contains("누락")
        );
    }
}
