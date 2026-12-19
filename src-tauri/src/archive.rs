use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, Once,
    },
    time::Instant,
};
use unicode_normalization::UnicodeNormalization;
use zip::{write::FileOptions, ZipArchive, ZipWriter};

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
fn ensure_rayon_pool() {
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
        if let Err(error) = fs::rename(staging.join(name), parent.join(name)) {
            for done in moved.iter().rev() {
                let _ = fs::rename(parent.join(done), staging.join(done));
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
            let destination = parent.join(folder_name);
            if fs::symlink_metadata(&destination).is_ok() {
                return Err(format!(
                    "같은 이름의 폴더가 이미 있습니다: {folder_name}. 기존 폴더는 덮어쓰지 않습니다."
                ));
            }
            let staged = staging.keep();
            if let Err(error) = fs::rename(&staged, &destination) {
                let _ = fs::remove_dir_all(&staged);
                return Err(format!("새 폴더에 압축을 풀지 못했습니다: {error}"));
            }
            Ok(destination)
        }
        Placement::Here => {
            move_into_place(staging.path(), parent)?;
            Ok(parent.to_path_buf())
        }
    }
}
pub fn inspect(path: &Path) -> Result<Info> {
    let mut zip = open(path)?;
    if zip.len() > MAX_ENTRIES {
        return Err("ZIP 항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
    }
    let mut entries = Vec::with_capacity(zip.len());
    let mut total = 0u64;
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(err)?;
        total = total.checked_add(file.size()).ok_or("전체 크기 오버플로")?;
        entries.push(Entry {
            name: file.name().into(),
            size: file.size(),
            compressed: file.compressed_size(),
            directory: file.is_dir(),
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

pub fn extract(
    path: &Path,
    destination: &Path,
    password: Option<&str>,
    limit: u64,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
    placement: Placement,
) -> Result<Outcome> {
    let started = Instant::now();
    let password = password.filter(|value| !value.is_empty());
    let mut zip = open(path)?;
    if zip.len() > MAX_ENTRIES {
        return Err("ZIP 항목 수가 안전 한도를 초과했습니다.".into());
    }
    let mut entries = Vec::with_capacity(zip.len());
    let mut sizes = Vec::with_capacity(zip.len());
    let mut total = 0u64;
    let mut encrypted = false;
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("작업을 취소했습니다.".into());
        }
        let file = zip.by_index_raw(i).map_err(err)?;
        encrypted |= file.encrypted();
        let mode = file.unix_mode().unwrap_or(0) & 0o170000;
        if file.is_symlink() || ![0, 0o100000, 0o040000].contains(&mode) {
            return Err(format!(
                "링크/특수 파일은 해제하지 않습니다: {}",
                file.name()
            ));
        }
        total = total.checked_add(file.size()).ok_or("전체 크기 오버플로")?;
        if total > limit {
            return Err(
                "예상 해제 크기가 설정된 한도를 초과합니다. 설정에서 한도를 확인하세요.".into(),
            );
        }
        entries.push((safe_name(file.name())?, file.is_dir()));
        sizes.push(file.size());
    }
    if encrypted && password.is_none() {
        return Err("PASSWORD_REQUIRED".into());
    }
    validate_paths(&entries)?;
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
        .map(|(relative, directory)| {
            let out = staging.path().join(relative);
            if *directory {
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
    order.sort_by_key(|&index| std::cmp::Reverse(sizes[index]));
    order.par_iter().try_for_each_init(
        || (zip.clone(), vec![0u8; BUFFER]),
        |(reader, buffer), &i| -> Result<()> {
            let (relative, dir) = &entries[i];
            task.check()?;
            if *dir {
                return Ok(());
            }
            let mut input = if let Some(pw) = password {
                reader.by_index_decrypt(i, pw.as_bytes())
            } else {
                reader.by_index(i)
            }
            .map_err(|e| format!("{}: {e}", relative.display()))?;
            let out = File::options()
                .write(true)
                .create_new(true)
                .open(staging.path().join(relative))
                .map_err(err)?;
            let mut out = out;
            let mut written = 0u64;
            let label = relative.to_string_lossy();
            loop {
                task.check()?;
                let count = input
                    .read(buffer)
                    .map_err(|e| format!("무결성 확인 실패 · {}: {e}", relative.display()))?;
                if count == 0 {
                    break;
                }
                written += count as u64;
                if written > sizes[i] {
                    return Err("실제 해제 크기가 ZIP 메타데이터를 초과했습니다.".into());
                }
                out.write_all(&buffer[..count]).map_err(err)?;
                task.advance(count as u64, &label);
            }
            if written != sizes[i] {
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
        files: entries.iter().filter(|(_, dir)| !dir).count(),
    })
}

pub fn create(
    sources: &[PathBuf],
    output: &Path,
    level: i64,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome> {
    create_as(sources, output, level, "zip", None, cancel, emit)
}
// 이미 압축된 데이터는 다시 deflate하지 않고 저장해 시간과 결과 크기를 모두 줄입니다.
fn is_precompressed(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "heif", "jxl", "mp4", "m4v", "mkv",
        "mov", "webm", "avi", "wmv", "flv", "mp3", "m4a", "aac", "ogg", "oga", "opus", "wma",
        "flac", "zip", "zipx", "7z", "rar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst",
        "lz4", "jar", "apk", "aab", "ipa", "epub", "docx", "xlsx", "pptx", "odt", "ods", "odp",
    ];
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| EXTENSIONS.contains(&value.to_ascii_lowercase().as_str()))
}
fn zip_options<'a>(
    path: Option<&Path>,
    level: i64,
    password: Option<&'a str>,
) -> FileOptions<'a, ()> {
    let stored = level == 0 || path.is_some_and(is_precompressed);
    let options = FileOptions::default()
        .compression_method(if stored {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        })
        .compression_level(if stored { None } else { Some(level) });
    match password {
        Some(password) => options.with_aes_encryption(zip::AesMode::Aes256, password),
        None => options,
    }
}
// 파일이 여러 개면 파일 단위로 병렬 압축합니다. 이미 압축된 파일은 I/O 부담만 반영합니다.
fn compression_workers(
    items: &[(PathBuf, String, bool, u64)],
    level: i64,
    password: Option<&str>,
) -> usize {
    if level == 0 && password.is_none() {
        return 1;
    }
    let files = items.iter().filter(|(_, _, directory, _)| !directory).count();
    let compressible = if level == 0 {
        files
    } else {
        items
            .iter()
            .filter(|(path, _, directory, _)| !directory && !is_precompressed(path))
            .count()
    };
    if files < 2 || compressible < 2 {
        return 1;
    }
    thread_count().min(files)
}
fn compression_ranges(
    items: &[(PathBuf, String, bool, u64)],
    workers: usize,
    level: i64,
) -> Vec<Range<usize>> {
    let weights: Vec<u64> = items
        .iter()
        .map(|(path, _, directory, size)| {
            if *directory {
                0
            } else if level != 0 && is_precompressed(path) {
                size / 16 + 1
            } else {
                size.saturating_add(1)
            }
        })
        .collect();
    let total: u64 = weights.iter().sum();
    let mut ranges = Vec::with_capacity(workers);
    let mut start = 0usize;
    let mut prefix = 0u64;
    for worker in 1..workers {
        let target = (total as u128 * worker as u128 / workers as u128) as u64;
        let mut end = start;
        while end < items.len() && prefix < target {
            prefix += weights[end];
            end += 1;
        }
        if end > start {
            ranges.push(start..end);
            start = end;
        }
    }
    if start < items.len() {
        ranges.push(start..items.len());
    }
    ranges
}
fn write_zip_worker(
    items: &[(PathBuf, String, bool, u64)],
    range: Range<usize>,
    level: i64,
    password: Option<&str>,
    parent: &Path,
    task: &Task<'_>,
) -> Result<ZipArchive<File>> {
    let file = tempfile::tempfile_in(parent).map_err(err)?;
    let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, file));
    let mut buffer = vec![0u8; BUFFER];
    for (source, name, directory, size) in &items[range] {
        task.check()?;
        if *directory {
            writer
                .add_directory(name, zip_options(None, level, password))
                .map_err(err)?;
            continue;
        }
        writer
            .start_file(
                name.as_str(),
                zip_options(Some(source), level, password).large_file(*size >= u32::MAX as u64),
            )
            .map_err(err)?;
        let mut input = File::open(source).map_err(err)?;
        let mut read = 0u64;
        loop {
            task.check()?;
            let count = input.read(&mut buffer).map_err(err)?;
            if count == 0 {
                break;
            }
            read += count as u64;
            if read > *size {
                return Err(format!("압축 중 원본 크기가 변경되었습니다: {name}"));
            }
            writer.write_all(&buffer[..count]).map_err(err)?;
            task.advance(count as u64, name);
        }
        if read != *size {
            return Err(format!("압축 중 원본 크기가 변경되었습니다: {name}"));
        }
    }
    let mut inner = writer.finish().map_err(err)?;
    inner.flush().map_err(err)?;
    let mut file = inner.into_inner().map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    ZipArchive::new(file).map_err(err)
}
const PARALLEL_CHUNK: usize = 1024 * 1024;
// 단일 파일 병렬 압축은 32비트 ZIP 크기 필드 한도 안에서만 사용합니다.
const PARALLEL_SINGLE_MIN: u64 = 8 * 1024 * 1024;
const PARALLEL_SINGLE_MAX: u64 = 3_758_096_384;
fn parallel_single_file<'a>(
    items: &'a [(PathBuf, String, bool, u64)],
    level: i64,
    password: Option<&str>,
) -> Option<&'a (PathBuf, String, bool, u64)> {
    if level == 0 || password.is_some() || thread_count() <= 1 {
        return None;
    }
    let mut found = None;
    for item in items {
        if item.2 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(item);
    }
    let file = found?;
    if is_precompressed(&file.0) || !(PARALLEL_SINGLE_MIN..PARALLEL_SINGLE_MAX).contains(&file.3) {
        return None;
    }
    Some(file)
}
// 청크마다 deflate 후 종료하지 않고 sync flush해 하나의 연속 스트림으로 붙입니다.
fn deflate_chunk(data: &[u8], level: i64, last: bool) -> Result<Vec<u8>> {
    let mut compressor = flate2::Compress::new(flate2::Compression::new(level as u32), false);
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 4096);
    let flush = if last {
        flate2::FlushCompress::Finish
    } else {
        flate2::FlushCompress::Sync
    };
    let mut input = data;
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity().max(64 * 1024));
        }
        let before_in = compressor.total_in();
        let before_out = compressor.total_out();
        let status = compressor
            .compress_vec(input, &mut out, flush)
            .map_err(err)?;
        let consumed = (compressor.total_in() - before_in) as usize;
        let produced = compressor.total_out() - before_out;
        input = &input[consumed..];
        if status == flate2::Status::StreamEnd {
            break;
        }
        let has_spare = out.len() < out.capacity();
        if last {
            if consumed == 0 && produced == 0 && has_spare {
                return Err("압축 스트림을 완료하지 못했습니다.".into());
            }
        } else if (input.is_empty() && produced > 0)
            || (consumed == 0 && produced == 0 && has_spare)
        {
            break;
        }
    }
    Ok(out)
}
fn write_u16(writer: &mut impl Write, value: u16) -> Result<()> {
    writer.write_all(&value.to_le_bytes()).map_err(err)
}
fn write_u32(writer: &mut impl Write, value: u32) -> Result<()> {
    writer.write_all(&value.to_le_bytes()).map_err(err)
}
fn write_single_local_header(writer: &mut impl Write, name: &[u8]) -> Result<()> {
    write_u32(writer, 0x0403_4b50)?;
    write_u16(writer, 20)?;
    write_u16(writer, 0x0800)?;
    write_u16(writer, 8)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0x0021)?;
    write_u32(writer, 0)?;
    write_u32(writer, 0)?;
    write_u32(writer, 0)?;
    write_u16(writer, name.len() as u16)?;
    write_u16(writer, 0)?;
    writer.write_all(name).map_err(err)
}
fn write_single_central_directory(
    writer: &mut impl Write,
    name: &[u8],
    crc: u32,
    compressed: u32,
    uncompressed: u32,
) -> Result<()> {
    write_u32(writer, 0x0201_4b50)?;
    write_u16(writer, 0x0314)?;
    write_u16(writer, 20)?;
    write_u16(writer, 0x0800)?;
    write_u16(writer, 8)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0x0021)?;
    write_u32(writer, crc)?;
    write_u32(writer, compressed)?;
    write_u32(writer, uncompressed)?;
    write_u16(writer, name.len() as u16)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u32(writer, 0)?;
    write_u32(writer, 0)?;
    writer.write_all(name).map_err(err)
}
fn write_single_eocd(
    writer: &mut impl Write,
    directory_size: u32,
    directory_offset: u32,
) -> Result<()> {
    write_u32(writer, 0x0605_4b50)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u16(writer, 1)?;
    write_u16(writer, 1)?;
    write_u32(writer, directory_size)?;
    write_u32(writer, directory_offset)?;
    write_u16(writer, 0)?;
    Ok(())
}
fn write_zip_single_parallel(
    items: &[(PathBuf, String, bool, u64)],
    item: &(PathBuf, String, bool, u64),
    parent: &Path,
    tmp: &mut tempfile::NamedTempFile,
    level: i64,
    task: &Task<'_>,
) -> Result<()> {
    let (source, name, _, size) = item;
    let name_bytes = name.as_bytes();
    if name_bytes.len() > u16::MAX as usize {
        return Err("파일 이름이 너무 깁니다.".into());
    }
    let window = thread_count().max(1) * 2;
    let total_chunks = size.div_ceil(PARALLEL_CHUNK as u64);
    ensure_rayon_pool();
    let file = tempfile::tempfile_in(parent).map_err(err)?;
    let mut writer = BufWriter::with_capacity(BUFFER, file);
    write_single_local_header(&mut writer, name_bytes)?;
    let mut input = File::open(source).map_err(err)?;
    let mut crc = crc32fast::Hasher::new();
    let mut compressed_total = 0u64;
    let mut next_chunk = 0u64;
    while next_chunk < total_chunks {
        task.check()?;
        let batch_end = (next_chunk + window as u64).min(total_chunks);
        let mut batch = Vec::with_capacity((batch_end - next_chunk) as usize);
        for index in next_chunk..batch_end {
            let offset = index * PARALLEL_CHUNK as u64;
            let length = (size - offset).min(PARALLEL_CHUNK as u64) as usize;
            let mut data = vec![0u8; length];
            if let Err(error) = input.read_exact(&mut data) {
                return Err(format!("압축 중 원본 크기가 변경되었습니다: {name} ({error})"));
            }
            crc.update(&data);
            batch.push((data, index + 1 == total_chunks));
        }
        let results: Vec<(usize, Result<Vec<u8>>)> = batch
            .into_par_iter()
            .map(|(data, last)| {
                let length = data.len();
                (length, deflate_chunk(&data, level, last))
            })
            .collect();
        for (length, result) in results {
            task.check()?;
            let bytes = result?;
            writer.write_all(&bytes).map_err(err)?;
            compressed_total += bytes.len() as u64;
            task.advance(length as u64, name);
        }
        next_chunk = batch_end;
    }
    let mut probe = [0u8; 1];
    if input.read(&mut probe).map_err(err)? != 0 {
        return Err(format!("압축 중 원본 크기가 변경되었습니다: {name}"));
    }
    if compressed_total >= u32::MAX as u64 {
        return Err("압축 결과가 ZIP 크기 한도를 초과했습니다.".into());
    }
    let crc = crc.finalize();
    writer.flush().map_err(err)?;
    let mut file = writer.into_inner().map_err(|error| error.to_string())?;
    let data_end = 30 + name_bytes.len() as u64 + compressed_total;
    file.seek(SeekFrom::Start(14)).map_err(err)?;
    file.write_all(&crc.to_le_bytes()).map_err(err)?;
    file.write_all(&(compressed_total as u32).to_le_bytes())
        .map_err(err)?;
    file.write_all(&(*size as u32).to_le_bytes()).map_err(err)?;
    file.seek(SeekFrom::Start(data_end)).map_err(err)?;
    write_single_central_directory(
        &mut file,
        name_bytes,
        crc,
        compressed_total as u32,
        *size as u32,
    )?;
    let directory_size = 46 + name_bytes.len() as u64;
    write_single_eocd(&mut file, directory_size as u32, data_end as u32)?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    let mut archive = ZipArchive::new(file).map_err(err)?;
    // 폴더 항목은 원래 순서대로 추가하고, 병렬 압축한 파일은 압축된 그대로 복사합니다.
    let mut final_writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, tmp.as_file_mut()));
    for (_, folder, directory, _) in items {
        task.check()?;
        if *directory {
            final_writer
                .add_directory(folder, zip_options(None, level, None))
                .map_err(err)?;
        } else {
            let entry = archive.by_index(0).map_err(err)?;
            final_writer.raw_copy_file(entry).map_err(err)?;
        }
    }
    let mut inner = final_writer.finish().map_err(err)?;
    inner.flush().map_err(err)?;
    Ok(())
}
fn write_zip_parallel(
    items: &[(PathBuf, String, bool, u64)],
    parent: &Path,
    tmp: &mut tempfile::NamedTempFile,
    level: i64,
    password: Option<&str>,
    task: &Task<'_>,
    cancel: &AtomicBool,
) -> Result<()> {
    let workers = compression_workers(items, level, password);
    let ranges = compression_ranges(items, workers, level);
    let archives =
        std::thread::scope(|scope| -> std::result::Result<Vec<ZipArchive<File>>, String> {
            let mut handles = Vec::with_capacity(ranges.len());
            for range in ranges {
                handles.push(
                    std::thread::Builder::new()
                        .name("dalzip-compress".into())
                        .spawn_scoped(scope, move || {
                            write_zip_worker(items, range, level, password, parent, task)
                        })
                        .map_err(err)?,
                );
            }
            let mut archives = Vec::with_capacity(handles.len());
            for handle in handles {
                let result = match handle.join() {
                    Ok(result) => result,
                    Err(_) => Err("압축 작업 중 오류가 발생했습니다.".into()),
                };
                match result {
                    Ok(archive) => archives.push(archive),
                    Err(error) => {
                        cancel.store(true, Ordering::Relaxed);
                        return Err(error);
                    }
                }
            }
            Ok(archives)
        })?;
    // 작업별 ZIP을 압축된 그대로 복사해 원래 항목 순서를 유지합니다.
    let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, tmp.as_file_mut()));
    for archive in archives {
        task.check()?;
        writer.merge_archive(archive).map_err(err)?;
    }
    let mut inner = writer.finish().map_err(err)?;
    inner.flush().map_err(err)?;
    Ok(())
}
pub fn create_as(
    sources: &[PathBuf],
    output: &Path,
    level: i64,
    format: &str,
    password: Option<&str>,
    cancel: &AtomicBool,
    emit: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome> {
    let started = Instant::now();
    let password = password.filter(|value| !value.is_empty());
    if !output
        .to_string_lossy()
        .to_lowercase()
        .ends_with(&format!(".{format}"))
    {
        return Err(format!(
            "저장 파일 이름은 .{format} 확장자로 끝나야 합니다."
        ));
    }
    if !["zip", "7z", "tar.gz"].contains(&format) {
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
    let parent = output
        .parent()
        .ok_or("출력 폴더가 없습니다.")?
        .canonicalize()
        .map_err(err)?;
    let output = parent.join(output.file_name().ok_or("출력 파일 이름이 없습니다.")?);
    if output.exists() {
        return Err("같은 이름의 파일이 있습니다. 다른 이름을 선택하세요.".into());
    }
    let mut items = Vec::new();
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
            let size = if item.file_type().is_file() {
                item.metadata().map_err(err)?.len()
            } else {
                0
            };
            total = total.checked_add(size).ok_or("전체 크기 오버플로")?;
            paths.push((path, item.file_type().is_dir()));
            items.push((
                item.path().to_owned(),
                name,
                item.file_type().is_dir(),
                size,
            ));
            if items.len() > MAX_ENTRIES {
                return Err("항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
            }
        }
    }
    validate_paths(&paths)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&parent).map_err(err)?;
    let task = Task::new(cancel, total, emit);
    if format != "zip" {
        crate::formats::write_archive(tmp.as_file_mut(), &items, format, level, &task, password)?;
    } else if let Some(file) = parallel_single_file(&items, level, password) {
        write_zip_single_parallel(&items, file, &parent, &mut tmp, level, &task)?;
    } else if compression_workers(&items, level, password) > 1 {
        write_zip_parallel(&items, &parent, &mut tmp, level, password, &task, cancel)?;
    } else {
        let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, tmp.as_file_mut()));
        let mut buffer = vec![0u8; BUFFER];
        for (source, name, directory, size) in &items {
            task.check()?;
            if *directory {
                writer
                    .add_directory(name, zip_options(None, level, password))
                    .map_err(err)?;
                continue;
            }
            writer
                .start_file(
                    name.as_str(),
                    zip_options(Some(source), level, password)
                        .large_file(*size >= u32::MAX as u64),
                )
                .map_err(err)?;
            let mut input = File::open(source).map_err(err)?;
            let mut read = 0u64;
            loop {
                task.check()?;
                let count = input.read(&mut buffer).map_err(err)?;
                if count == 0 {
                    break;
                }
                read += count as u64;
                if read > *size {
                    return Err(format!("압축 중 원본 크기가 변경되었습니다: {name}"));
                }
                writer.write_all(&buffer[..count]).map_err(err)?;
                task.advance(count as u64, name);
            }
            if read != *size {
                return Err(format!("압축 중 원본 크기가 변경되었습니다: {name}"));
            }
        }
        writer.finish().map_err(err)?.flush().map_err(err)?;
    }
    task.check()?;
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist_noclobber(&output).map_err(err)?;
    Ok(Outcome {
        warning: None,
        path: output.to_string_lossy().into(),
        bytes: total,
        seconds: started.elapsed().as_secs_f64(),
        files: items.iter().filter(|i| !i.2).count(),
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
        let actual: Vec<String> = info.entries.iter().map(|entry| entry.name.clone()).collect();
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
        assert_eq!(fs::read(root.join("src/photo.JPG")).unwrap().len(), 64 * 1024);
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
                *byte = seed.wrapping_add(offset as u8).rotate_left((index % 7) as u32);
            }
        }
        fs::write(&source, &data).unwrap();
        let cancel = AtomicBool::new(false);
        // 폴더 선택(디렉터리 항목 포함)과 파일 단독 선택 모두 병렬 경로를 사용합니다.
        for (index, selected) in [folder.clone(), source.clone()].into_iter().enumerate() {
            let zip = tmp.path().join(format!("big-{index}.zip"));
            let outcome = create(std::slice::from_ref(&selected), &zip, 1, &cancel, &|_| {})
                .unwrap();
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
            let extracted = Path::new(&out.path).join(
                if index == 0 {
                    "큰 폴더/큰 파일.bin"
                } else {
                    "큰 파일.bin"
                },
            );
            assert_eq!(fs::read(extracted).unwrap(), data);
            let info = inspect(&zip).unwrap();
            let entry = info
                .entries
                .iter()
                .find(|entry| !entry.directory)
                .unwrap();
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
        assert_eq!(fs::read(target.path().join("source/a.txt")).unwrap(), b"keep");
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
        // 같은 이름의 폴더가 이미 있으면 덮어쓰지 않습니다.
        assert!(extract(
            &zip,
            tmp.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Named,
        )
        .is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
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
}
