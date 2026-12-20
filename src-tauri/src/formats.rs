use crate::archive::{
    self, err, safe_name, validate_paths, verify_source, Entry, ExtractOptions, Info, Item,
    NameEncoding, Outcome, Placement, Progress, Result, Task, VerifyIssue, VerifyReport, BUFFER,
    MAX_ENTRIES, PASSWORD_INCORRECT, PASSWORD_REQUIRED,
};
use crate::split::ResolvedArchive;
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::AtomicBool,
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    time::Instant,
};

fn kind(path: &Path) -> String {
    let name = path.to_string_lossy().to_lowercase();
    for (suffix, format) in [
        (".tar.gz", "tar.gz"),
        (".tgz", "tar.gz"),
        (".tar.bz2", "tar.bz2"),
        (".tbz2", "tar.bz2"),
        (".tar.xz", "tar.xz"),
        (".txz", "tar.xz"),
        (".tar.zst", "tar.zst"),
    ] {
        if name.ends_with(suffix) {
            return format.into();
        }
    }
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_lowercase()
}
fn decoder(path: &Path, format: &str) -> Result<Box<dyn Read>> {
    let file = BufReader::with_capacity(BUFFER, File::open(path).map_err(err)?);
    Ok(match format.rsplit('.').next().unwrap_or(format) {
        "gz" => Box::new(flate2::read::MultiGzDecoder::new(file)),
        "bz2" => Box::new(bzip2::read::MultiBzDecoder::new(file)),
        "xz" => Box::new(lzma_rust2::XzReader::new(file, true)),
        "zst" => Box::new(zstd::stream::read::Decoder::new(file).map_err(err)?),
        "tar" => Box::new(file),
        _ => return Err("지원하지 않는 압축 형식입니다.".into()),
    })
}
struct Bounded<R> {
    reader: R,
    remaining: u64,
}
impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let max = buf.len().min(self.remaining.saturating_add(1) as usize);
        let n = self.reader.read(&mut buf[..max])?;
        if n as u64 > self.remaining {
            return Err(io::Error::other("해제 크기가 안전 한도를 초과했습니다."));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}
fn sz_error(error: sevenz_rust2::Error) -> String {
    match error {
        sevenz_rust2::Error::PasswordRequired => PASSWORD_REQUIRED.into(),
        sevenz_rust2::Error::MaybeBadPassword(_) => PASSWORD_INCORRECT.into(),
        _ => err(error),
    }
}
fn seven_entry(file: &sevenz_rust2::ArchiveEntry) -> Result<Entry> {
    let mode = file.windows_attributes >> 16 & 0o170000;
    if file.is_anti_item
        || file.windows_attributes & 0x400 != 0
        || ![0, 0o100000, 0o040000].contains(&mode)
    {
        return Err(format!("링크/특수 항목을 지원하지 않습니다: {}", file.name));
    }
    Ok(Entry {
        name: file.name.clone(),
        size: file.size,
        compressed: file.compressed_size,
        directory: file.is_directory,
        encrypted: false,
    })
}
fn tar_entry<R: Read>(file: &tar::Entry<'_, R>) -> Result<Entry> {
    let ty = file.header().entry_type();
    if !ty.is_file() && !ty.is_dir() {
        return Err("TAR의 링크/특수 항목은 지원하지 않습니다.".into());
    }
    let path = file.path().map_err(err)?;
    let name = path
        .to_str()
        .ok_or("UTF-8로 표현할 수 없는 TAR 이름입니다.")?
        .strip_prefix("./")
        .unwrap_or(path.to_str().unwrap())
        .to_owned();
    Ok(Entry {
        name,
        size: file.size(),
        compressed: 0,
        directory: ty.is_dir(),
        encrypted: false,
    })
}
fn check_entries(entries: &[Entry], limit: u64) -> Result<u64> {
    if entries.len() > MAX_ENTRIES {
        return Err("항목 수가 안전 한도(100,000개)를 초과했습니다.".into());
    }
    let mut total = 0u64;
    let mut paths = Vec::new();
    for entry in entries {
        total = total.checked_add(entry.size).ok_or("전체 크기 오버플로")?;
        if total > limit {
            return Err("해제 크기가 설정된 한도를 초과했습니다.".into());
        }
        paths.push((safe_name(&entry.name)?, entry.directory));
    }
    validate_paths(&paths)?;
    Ok(total)
}
pub fn inspect(path: &Path, password: Option<&str>, limit: u64) -> Result<Info> {
    inspect_with_encoding(path, password, limit, NameEncoding::Auto)
}
pub fn inspect_with_encoding(
    path: &Path,
    password: Option<&str>,
    limit: u64,
    encoding: NameEncoding,
) -> Result<Info> {
    let resolved = ResolvedArchive::open(path)?;
    let work_path = resolved.path.as_path();
    let password = password.filter(|value| !value.is_empty());
    let format = kind(work_path);
    if format == "zip" || format == "zipx" {
        let mut info = archive::inspect_with_encoding(work_path, encoding)?;
        info.path = path.to_string_lossy().into();
        info.archive_size = resolved.archive_size;
        return Ok(info);
    }
    let mut size_known = true;
    let entries = match format.as_str() {
        "7z" => {
            let reader =
                sevenz_rust2::ArchiveReader::open(work_path, password.unwrap_or("").into())
                    .map_err(sz_error)?;
            if reader.archive().files.len() > MAX_ENTRIES {
                return Err("항목 수가 안전 한도를 초과했습니다.".into());
            }
            let encrypted = reader.archive().blocks.iter().any(|b| {
                b.coders
                    .iter()
                    .any(|c| c.encoder_method_id() == sevenz_rust2::EncoderMethod::ID_AES256_SHA256)
            });
            reader
                .archive()
                .files
                .iter()
                .map(|file| {
                    let mut entry = seven_entry(file)?;
                    entry.encrypted = encrypted;
                    Ok(entry)
                })
                .collect::<Result<Vec<_>>>()?
        }
        "rar" => crate::rar::inspect(work_path, password)?,
        v if v.starts_with("tar") => {
            let mut tar = tar::Archive::new(Bounded {
                reader: decoder(work_path, &format)?,
                remaining: limit.saturating_add(64 * 1024 * 1024),
            });
            let mut entries = Vec::new();
            for file in tar.entries().map_err(err)? {
                let file = file.map_err(err)?;
                let entry = tar_entry(&file)?;
                if entry.name.is_empty() && entry.directory {
                    continue;
                }
                entries.push(entry);
                if entries.len() > MAX_ENTRIES {
                    return Err("항목 수가 안전 한도를 초과했습니다.".into());
                }
            }
            entries
        }
        "gz" | "bz2" | "xz" | "zst" => {
            size_known = false;
            vec![Entry {
                name: work_path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or("file")
                    .into(),
                size: 0,
                compressed: resolved.archive_size,
                directory: false,
                encrypted: false,
            }]
        }
        _ => return Err("지원 형식: ZIP, 7Z, RAR, TAR, GZ, BZ2, XZ, ZST".into()),
    };
    let total_size = check_entries(&entries, limit)?;
    Ok(Info {
        format: format.to_uppercase(),
        size_known,
        path: path.to_string_lossy().into(),
        entries,
        total_size,
        archive_size: resolved.archive_size,
    })
}

// 모든 추가 포맷은 직접 파일을 쓰는 공통 경로를 사용하고, 라이브러리의 자동 경로 해제를 사용하지 않습니다.
pub(crate) struct Sink<'a> {
    root: &'a Path,
    task: Task<'a>,
    limit: u64,
    pub bytes: u64,
    pub files: usize,
    output: Option<BufWriter<File>>,
    expected: Option<u64>,
    current: u64,
    name: String,
    paths: Vec<(PathBuf, bool)>,
    selected: Option<&'a HashSet<usize>>,
    selection_by_name: Option<&'a HashSet<String>>,
    seen: usize,
    skip: bool,
}
impl<'a> Sink<'a> {
    fn new(
        root: &'a Path,
        total: u64,
        limit: u64,
        cancel: &'a AtomicBool,
        emit: &'a (dyn Fn(Progress) + Sync),
        selected: Option<&'a HashSet<usize>>,
    ) -> Self {
        Self {
            root,
            task: Task::new(cancel, total, emit),
            limit,
            bytes: 0,
            files: 0,
            output: None,
            expected: None,
            current: 0,
            name: String::new(),
            paths: Vec::new(),
            selected,
            selection_by_name: None,
            seen: 0,
            skip: false,
        }
    }
    pub(crate) fn start(&mut self, entry: &Entry, known: bool) -> Result<()> {
        let index = self.seen;
        self.seen += 1;
        self.skip = if let Some(names) = self.selection_by_name {
            !names.contains(&entry.name)
        } else {
            self.selected
                .is_some_and(|selected| !selected.contains(&index))
        };
        if self.skip {
            return self.task.check();
        }
        self.task.check()?;
        let relative = safe_name(&entry.name)?;
        self.paths.push((relative.clone(), entry.directory));
        if self.paths.len() > MAX_ENTRIES {
            return Err("항목 수가 안전 한도를 초과했습니다.".into());
        }
        let path = self.root.join(&relative);
        self.name = entry.name.clone();
        self.current = 0;
        self.expected = known.then_some(entry.size);
        if entry.directory {
            fs::create_dir_all(&path).map_err(err)?;
            self.output = None;
        } else {
            fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
            self.output = Some(BufWriter::with_capacity(
                BUFFER,
                File::options()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map_err(err)?,
            ));
            self.files += 1;
        }
        Ok(())
    }
    pub(crate) fn write(&mut self, data: &[u8]) -> Result<()> {
        self.task.check()?;
        if self.skip {
            return Ok(());
        }
        self.current = self
            .current
            .checked_add(data.len() as u64)
            .ok_or("크기 오버플로")?;
        self.bytes = self
            .bytes
            .checked_add(data.len() as u64)
            .ok_or("크기 오버플로")?;
        if self.bytes > self.limit || self.expected.is_some_and(|n| self.current > n) {
            return Err("실제 해제 크기가 한도를 초과했습니다.".into());
        }
        self.output
            .as_mut()
            .ok_or("폴더 항목에 파일 데이터가 있습니다.")?
            .write_all(data)
            .map_err(err)?;
        self.task.advance(data.len() as u64, &self.name);
        Ok(())
    }
    pub(crate) fn finish_entry(&mut self) -> Result<()> {
        if self.skip {
            return self.task.check();
        }
        if let Some(mut output) = self.output.take() {
            if self.expected.is_some_and(|n| self.current != n) {
                return Err("해제된 파일 크기가 일치하지 않습니다.".into());
            }
            output.flush().map_err(err)?;
        }
        self.task.check()
    }
    fn copy(&mut self, input: &mut dyn Read) -> Result<()> {
        if self.skip {
            return self.task.check();
        }
        let mut buffer = vec![0; BUFFER];
        loop {
            self.task.check()?;
            let n = input.read(&mut buffer).map_err(err)?;
            if n == 0 {
                break;
            }
            self.write(&buffer[..n])?;
        }
        self.finish_entry()
    }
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
    let resolved = ResolvedArchive::open(path)?;
    let work_path = resolved.path.as_path();
    let format = kind(work_path);
    let password = password.filter(|value| !value.is_empty());
    if format == "zip" || format == "zipx" {
        return archive::extract_with_options(
            work_path,
            destination,
            password,
            limit,
            cancel,
            emit,
            placement,
            options,
        );
    }
    let start = Instant::now();
    let info = inspect_with_encoding(work_path, password, limit, options.encoding)?;
    if let Some(selected) = options.selected {
        if selected.is_empty() || selected.iter().any(|index| *index >= info.entries.len()) {
            return Err("선택한 항목이 올바르지 않습니다.".into());
        }
    }
    let selected_total = match options.selected {
        Some(selected) => info
            .entries
            .iter()
            .enumerate()
            .filter(|(index, _)| selected.contains(index))
            .try_fold(0u64, |sum, (_, entry)| sum.checked_add(entry.size))
            .ok_or("전체 크기 오버플로")?,
        None => info.total_size,
    };
    let parent = destination.canonicalize().map_err(err)?;
    let stem = archive::archive_stem(work_path);
    let prefix = format!(
        "{}-",
        stem.chars()
            .filter(|c| c.is_alphanumeric() || *c == '-')
            .take(48)
            .collect::<String>()
    );
    let staging = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(&parent)
        .map_err(err)?;
    let selected_names: HashSet<String> = options
        .selected
        .map(|selected| {
            info.entries
                .iter()
                .enumerate()
                .filter(|(index, _)| selected.contains(index))
                .map(|(_, entry)| entry.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut sink = Sink::new(
        staging.path(),
        selected_total,
        limit,
        cancel,
        emit,
        options.selected,
    );
    if format == "7z" && options.selected.is_some() {
        // 7Z for_each_entries는 파일 블록을 먼저, 스트림 없는 폴더를 나중에 방문하므로 이름으로 선택합니다.
        sink.selection_by_name = Some(&selected_names);
    }
    match format.as_str() {
        "7z" => {
            if password.is_none() && info.entries.iter().any(|entry| entry.encrypted) {
                return Err(PASSWORD_REQUIRED.into());
            }
            let mut reader =
                sevenz_rust2::ArchiveReader::open(work_path, password.unwrap_or("").into())
                    .map_err(sz_error)?;
            reader.set_thread_count(archive::thread_count() as u32);
            reader
                .for_each_entries(|entry, data| {
                    let entry = seven_entry(entry).map_err(io::Error::other)?;
                    sink.start(&entry, true).map_err(io::Error::other)?;
                    sink.copy(data).map_err(io::Error::other)?;
                    Ok(true)
                })
                .map_err(sz_error)?;
        }
        "rar" => crate::rar::extract(work_path, password, &mut sink)?,
        v if v.starts_with("tar") => {
            let mut tar = tar::Archive::new(Bounded {
                reader: decoder(work_path, &format)?,
                remaining: limit.saturating_add(64 * 1024 * 1024),
            });
            for file in tar.entries().map_err(err)? {
                let mut file = file.map_err(err)?;
                let entry = tar_entry(&file)?;
                if entry.name.is_empty() && entry.directory {
                    continue;
                }
                sink.start(&entry, true)?;
                sink.copy(&mut file)?;
            }
            // TAR 종료 블록 뒤의 압축 스트림도 끝까지 읽어 체크섬과 크기 제한을 확인합니다.
            let mut reader = tar.into_inner();
            let mut buffer = vec![0; BUFFER];
            loop {
                sink.task.check()?;
                if reader.read(&mut buffer).map_err(err)? == 0 {
                    break;
                }
            }
        }
        _ => {
            sink.start(&info.entries[0], false)?;
            sink.copy(&mut decoder(work_path, &format)?)?;
        }
    }
    validate_paths(&sink.paths)?;
    sink.task.check()?;
    let bytes = sink.bytes;
    let files = sink.files;
    drop(sink);
    let result = archive::publish(staging, &parent, placement, &stem)?;
    Ok(Outcome {
        warning: None,
        path: result.to_string_lossy().into(),
        bytes,
        files,
        seconds: start.elapsed().as_secs_f64(),
        parts: resolved.parts,
    })
}

pub fn verify(
    path: &Path,
    password: Option<&str>,
    limit: u64,
    encoding: NameEncoding,
) -> Result<VerifyReport> {
    let resolved = ResolvedArchive::open(path)?;
    let work_path = resolved.path.as_path();
    let password = password.filter(|value| !value.is_empty());
    let format = kind(work_path);
    if format == "zip" || format == "zipx" {
        let (checked_files, checked_bytes, issues) =
            archive::verify_zip(work_path, password, limit, encoding)?;
        return Ok(VerifyReport {
            path: path.to_string_lossy().into(),
            format: "ZIP".into(),
            checked_files,
            checked_bytes,
            ok: issues.is_empty(),
            issues,
        });
    }
    let info = inspect_with_encoding(work_path, password, limit, encoding)?;
    let (checked_files, checked_bytes, issues) = match format.as_str() {
        "7z" => verify_sevenz(work_path, password, limit)?,
        "rar" => match crate::rar::verify(work_path, password) {
            Ok(files) => (
                files,
                info.entries
                    .iter()
                    .filter(|entry| !entry.directory)
                    .map(|entry| entry.size)
                    .sum(),
                Vec::new(),
            ),
            Err(error) if error == PASSWORD_REQUIRED || error == PASSWORD_INCORRECT => {
                return Err(error)
            }
            Err(error) => (
                0,
                0,
                vec![VerifyIssue {
                    name: "RAR".into(),
                    error,
                }],
            ),
        },
        v if v.starts_with("tar") => verify_tar(work_path, &format, limit)?,
        "gz" | "bz2" | "xz" | "zst" => {
            verify_stream(work_path, &format, &info.entries[0].name, limit)?
        }
        _ => return Err("지원하지 않는 검사 형식입니다.".into()),
    };
    Ok(VerifyReport {
        path: path.to_string_lossy().into(),
        format: info.format,
        checked_files,
        checked_bytes,
        ok: issues.is_empty(),
        issues,
    })
}

fn verify_sevenz(
    path: &Path,
    password: Option<&str>,
    limit: u64,
) -> Result<(usize, u64, Vec<VerifyIssue>)> {
    let mut reader =
        sevenz_rust2::ArchiveReader::open(path, password.unwrap_or("").into()).map_err(sz_error)?;
    reader.set_thread_count(archive::thread_count() as u32);
    let mut checked_files = 0usize;
    let mut checked_bytes = 0u64;
    let mut issues = Vec::new();
    let mut buffer = vec![0u8; BUFFER];
    let result = reader.for_each_entries(|entry, data| {
        let entry = seven_entry(entry).map_err(io::Error::other)?;
        if entry.directory {
            return Ok(true);
        }
        checked_files += 1;
        let mut written = 0u64;
        loop {
            let count = data.read(&mut buffer).map_err(io::Error::other)?;
            if count == 0 {
                break;
            }
            written = written.saturating_add(count as u64);
            checked_bytes = checked_bytes.saturating_add(count as u64);
            if checked_bytes > limit || written > entry.size {
                return Err(sevenz_rust2::Error::from(io::Error::other(
                    "검사 중 해제 크기가 설정된 한도를 초과했습니다.",
                )));
            }
        }
        if written != entry.size {
            return Err(sevenz_rust2::Error::from(io::Error::other(
                "파일 크기가 압축 메타데이터와 일치하지 않습니다.",
            )));
        }
        Ok(true)
    });
    if let Err(error) = result {
        let message = sz_error(error);
        if message == PASSWORD_REQUIRED || message == PASSWORD_INCORRECT {
            return Err(message);
        }
        issues.push(VerifyIssue {
            name: "7Z".into(),
            error: message,
        });
    }
    Ok((checked_files, checked_bytes, issues))
}

fn verify_tar(path: &Path, format: &str, limit: u64) -> Result<(usize, u64, Vec<VerifyIssue>)> {
    let mut checked_files = 0usize;
    let mut checked_bytes = 0u64;
    let mut issues = Vec::new();
    let mut current = String::new();
    let mut buffer = vec![0u8; BUFFER];
    let result: Result<()> = (|| {
        let mut tar = tar::Archive::new(Bounded {
            reader: decoder(path, format)?,
            remaining: limit.saturating_add(64 * 1024 * 1024),
        });
        for file in tar.entries().map_err(err)? {
            let mut file = file.map_err(err)?;
            let entry = tar_entry(&file)?;
            if entry.name.is_empty() && entry.directory {
                continue;
            }
            if entry.directory {
                continue;
            }
            checked_files += 1;
            current = entry.name.clone();
            loop {
                let count = file
                    .read(&mut buffer)
                    .map_err(|error| format!("{}: {error}", current))?;
                if count == 0 {
                    break;
                }
                checked_bytes = checked_bytes
                    .checked_add(count as u64)
                    .ok_or("전체 크기 오버플로")?;
                if checked_bytes > limit {
                    return Err("검사 중 해제 크기가 설정된 한도를 초과했습니다.".into());
                }
            }
        }
        // TAR 끝 블록 뒤의 압축 스트림 체크섬까지 확인합니다.
        let mut reader = tar.into_inner();
        loop {
            if reader.read(&mut buffer).map_err(err)? == 0 {
                break;
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        issues.push(VerifyIssue {
            name: if current.is_empty() {
                format.into()
            } else {
                current
            },
            error,
        });
    }
    Ok((checked_files, checked_bytes, issues))
}

fn verify_stream(
    path: &Path,
    format: &str,
    name: &str,
    limit: u64,
) -> Result<(usize, u64, Vec<VerifyIssue>)> {
    let mut checked_bytes = 0u64;
    let mut issues = Vec::new();
    let mut buffer = vec![0u8; BUFFER];
    let mut reader = decoder(path, format)?;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                checked_bytes = checked_bytes
                    .checked_add(count as u64)
                    .ok_or("전체 크기 오버플로")?;
                if checked_bytes > limit {
                    return Err("검사 중 해제 크기가 설정된 한도를 초과했습니다.".into());
                }
            }
            Err(error) => {
                issues.push(VerifyIssue {
                    name: name.into(),
                    error: error.to_string(),
                });
                break;
            }
        }
    }
    Ok((1, checked_bytes, issues))
}

struct Source<'a> {
    file: File,
    task: &'a Task<'a>,
    name: &'a str,
    remaining: u64,
}
impl Read for Source<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.task.check().map_err(io::Error::other)?;
        let count = self.file.read(buffer)?;
        if count as u64 > self.remaining || (count == 0 && self.remaining != 0) {
            return Err(io::Error::other("압축 중 원본 크기가 변경되었습니다."));
        }
        self.remaining -= count as u64;
        self.task.advance(count as u64, self.name);
        Ok(count)
    }
}
const SEVENZ_MT_MIN: u64 = 8 * 1024 * 1024;
const SEVENZ_BATCH_BYTES: u64 = 256 * 1024 * 1024;
// LZMA2 MT 스레드 상한입니다. 레벨 9는 사전이 커서 메모리를 고려해 낮춥니다.
fn sevenz_mt_thread_limit(level: i64) -> usize {
    let cores = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1);
    if level >= 9 {
        cores.min(16)
    } else {
        cores.min(32)
    }
}
fn sevenz_file_mt(size: u64, max_threads: usize) -> Option<(usize, u64)> {
    let threads = max_threads.min((size / (2 * 1024 * 1024)).max(1) as usize);
    if threads <= 1 {
        return None;
    }
    Some((threads, (size / threads as u64).max(1024 * 1024)))
}
// 폴더(파일)마다 새 메서드를 만들어 AES salt/IV를 재사용하지 않습니다.
fn sevenz_methods(
    level: i64,
    password: Option<&str>,
    mt: Option<(usize, u64)>,
) -> Vec<sevenz_rust2::EncoderConfiguration> {
    let mut methods = Vec::new();
    if let Some(password) = password {
        methods.push(sevenz_rust2::encoder_options::AesEncoderOptions::new(password.into()).into());
    }
    methods.push(if level == 0 {
        sevenz_rust2::EncoderMethod::COPY.into()
    } else {
        let lzma = match mt {
            Some((threads, chunk_size)) => {
                sevenz_rust2::encoder_options::Lzma2Options::from_level_mt(
                    level as u32,
                    threads.max(1) as u32,
                    chunk_size,
                )
            }
            None => sevenz_rust2::encoder_options::Lzma2Options::from_level(level as u32),
        };
        sevenz_rust2::EncoderConfiguration::new(sevenz_rust2::EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(lzma))
    });
    methods
}
pub(crate) fn write_archive(
    output: &mut File,
    items: &[Item],
    format: &str,
    level: i64,
    task: &Task<'_>,
    password: Option<&str>,
    encrypt_header: bool,
) -> Result<()> {
    if format == "7z" {
        let mut writer = sevenz_rust2::ArchiveWriter::new(BufWriter::with_capacity(BUFFER, output))
            .map_err(err)?;
        writer.set_encrypt_header(password.is_some() && encrypt_header);
        writer.set_content_methods(sevenz_methods(level, password, None));
        let file_count = items.iter().filter(|item| !item.directory).count();
        let single_size = items
            .iter()
            .find(|item| !item.directory)
            .map_or(0, |item| item.size);
        let parallel_files = level != 0
            && sevenz_mt_thread_limit(level) > 1
            && (file_count >= 2 || (file_count == 1 && single_size >= SEVENZ_MT_MIN));
        if parallel_files && file_count == 1 {
            // 단일 큰 파일은 LZMA2 내부 청크 병렬로 압축합니다.
            let (threads, chunk_size) = sevenz_file_mt(single_size, sevenz_mt_thread_limit(level))
                .unwrap_or((1, single_size.max(1024 * 1024)));
            for item in items {
                task.check()?;
                verify_source(item)?;
                let entry = sevenz_rust2::ArchiveEntry::from_path(&item.path, item.name.clone());
                if item.directory {
                    writer
                        .push_archive_entry(entry, None::<Source>)
                        .map_err(err)?;
                    continue;
                }
                let methods = std::sync::Arc::new(sevenz_methods(
                    level,
                    password,
                    Some((threads, chunk_size)),
                ));
                let source = Source {
                    file: File::open(&item.path).map_err(err)?,
                    task,
                    name: &item.name,
                    remaining: item.size,
                };
                let block = sevenz_rust2::prepare_block(
                    methods,
                    vec![entry],
                    vec![sevenz_rust2::SourceReader::new(source)],
                )
                .map_err(err)?;
                verify_source(item)?;
                writer.push_prepared_block(block).map_err(err)?;
            }
        } else if parallel_files {
            // 파일별 독립 블록을 병렬 압축한 뒤 원래 순서대로 기록합니다.
            archive::ensure_rayon_pool();
            let thread_limit = sevenz_mt_thread_limit(level);
            let file_threads = if file_count >= 2 && file_count < thread_limit {
                (thread_limit / file_count).max(1)
            } else {
                1
            };
            let window = archive::thread_count().max(1) * 2;
            let mut start = 0usize;
            while start < items.len() {
                task.check()?;
                let mut end = start;
                let mut bytes = 0u64;
                let mut files = 0usize;
                while end < items.len() && end - start < window {
                    let item = &items[end];
                    if !item.directory {
                        if files > 0 && bytes.saturating_add(item.size) > SEVENZ_BATCH_BYTES {
                            break;
                        }
                        bytes = bytes.saturating_add(item.size);
                        files += 1;
                    }
                    end += 1;
                }
                if end == start {
                    end += 1;
                }
                let batch = &items[start..end];
                let results: Vec<Result<Option<sevenz_rust2::PreparedBlock>>> = batch
                    .par_iter()
                    .map(|item| -> Result<Option<sevenz_rust2::PreparedBlock>> {
                        task.check()?;
                        verify_source(item)?;
                        if item.directory {
                            return Ok(None);
                        }
                        let mt = sevenz_file_mt(item.size, file_threads);
                        let methods = std::sync::Arc::new(sevenz_methods(level, password, mt));
                        let entry =
                            sevenz_rust2::ArchiveEntry::from_path(&item.path, item.name.clone());
                        let source = Source {
                            file: File::open(&item.path).map_err(err)?,
                            task,
                            name: &item.name,
                            remaining: item.size,
                        };
                        let block = sevenz_rust2::prepare_block(
                            methods,
                            vec![entry],
                            vec![sevenz_rust2::SourceReader::new(source)],
                        )
                        .map_err(err)?;
                        verify_source(item)?;
                        Ok(Some(block))
                    })
                    .collect();
                for (item, result) in batch.iter().zip(results) {
                    task.check()?;
                    match result? {
                        Some(block) => {
                            writer.push_prepared_block(block).map_err(err)?;
                        }
                        None => {
                            let entry = sevenz_rust2::ArchiveEntry::from_path(
                                &item.path,
                                item.name.clone(),
                            );
                            writer
                                .push_archive_entry(entry, None::<Source>)
                                .map_err(err)?;
                        }
                    }
                }
                start = end;
            }
        } else {
            for item in items {
                task.check()?;
                verify_source(item)?;
                let entry = sevenz_rust2::ArchiveEntry::from_path(&item.path, item.name.clone());
                if item.directory {
                    writer
                        .push_archive_entry(entry, None::<Source>)
                        .map_err(err)?;
                    continue;
                }
                writer.set_content_methods(sevenz_methods(level, password, None));
                let source = Some(Source {
                    file: File::open(&item.path).map_err(err)?,
                    task,
                    name: &item.name,
                    remaining: item.size,
                });
                writer.push_archive_entry(entry, source).map_err(err)?;
                verify_source(item)?;
            }
        }
        writer.finish().map_err(err)?.flush().map_err(err)?;
    } else if format == "tar.zst" {
        let encoder = zstd::stream::write::Encoder::new(
            BufWriter::with_capacity(BUFFER, output),
            level.clamp(1, 22) as i32,
        )
        .map_err(err)?;
        let mut tar = tar::Builder::new(encoder);
        append_tar_items(&mut tar, items, task)?;
        tar.into_inner()
            .map_err(err)?
            .finish()
            .map_err(err)?
            .flush()
            .map_err(err)?;
    } else if format == "tar.xz" {
        let encoder = lzma_rust2::XzWriter::new(
            BufWriter::with_capacity(BUFFER, output),
            lzma_rust2::XzOptions::with_preset(level.clamp(0, 9) as u32),
        )
        .map_err(err)?;
        let mut tar = tar::Builder::new(encoder);
        append_tar_items(&mut tar, items, task)?;
        tar.into_inner()
            .map_err(err)?
            .finish()
            .map_err(err)?
            .flush()
            .map_err(err)?;
    } else if format == "tar.bz2" {
        let encoder = bzip2::write::BzEncoder::new(
            BufWriter::with_capacity(BUFFER, output),
            bzip2::Compression::new(level.clamp(1, 9) as u32),
        );
        let mut tar = tar::Builder::new(encoder);
        append_tar_items(&mut tar, items, task)?;
        tar.into_inner()
            .map_err(err)?
            .finish()
            .map_err(err)?
            .flush()
            .map_err(err)?;
    } else {
        let total: u64 = items
            .iter()
            .filter(|item| !item.directory)
            .fold(0u64, |sum, item| sum.saturating_add(item.size));
        if level > 0 && total >= GZ_PARALLEL_MIN && archive::thread_count() > 1 {
            write_tar_gz_parallel(output, items, level, task)?;
            return Ok(());
        }
        let gz = flate2::write::GzEncoder::new(
            BufWriter::with_capacity(BUFFER, output),
            flate2::Compression::new(level as u32),
        );
        let mut tar = tar::Builder::new(gz);
        append_tar_items(&mut tar, items, task)?;
        tar.into_inner()
            .map_err(err)?
            .finish()
            .map_err(err)?
            .flush()
            .map_err(err)?;
    }
    Ok(())
}

fn append_tar_items<W: Write>(
    tar: &mut tar::Builder<W>,
    items: &[Item],
    task: &Task<'_>,
) -> Result<()> {
    for item in items {
        task.check()?;
        verify_source(item)?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&fs::metadata(&item.path).map_err(err)?);
        header.set_size(item.size);
        header.set_cksum();
        if item.directory {
            tar.append_data(&mut header, &item.name, io::empty())
                .map_err(err)?;
        } else {
            let source = Source {
                file: File::open(&item.path).map_err(err)?,
                task,
                name: &item.name,
                remaining: item.size,
            };
            tar.append_data(&mut header, &item.name, source)
                .map_err(err)?;
            verify_source(item)?;
        }
    }
    Ok(())
}

// TAR.GZ 병렬 경로입니다. TAR 스트림을 2MiB gzip 멤버로 나눠 압축하고
// 완성된 멤버를 순서대로 이어 붙입니다. RFC 1952 다중 멤버 gzip입니다.
const GZ_CHUNK: usize = 2 * 1024 * 1024;
const GZ_PARALLEL_MIN: u64 = 8 * 1024 * 1024;

struct GzChunkSink {
    sender: SyncSender<(u64, Vec<u8>)>,
    buffer: Vec<u8>,
    index: u64,
}
impl GzChunkSink {
    fn send_chunk(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::replace(&mut self.buffer, Vec::with_capacity(GZ_CHUNK));
        self.sender
            .send((self.index, data))
            .map_err(|_| io::Error::other("TAR.GZ 압축 작업이 중단되었습니다."))?;
        self.index += 1;
        Ok(())
    }
}
impl Write for GzChunkSink {
    fn write(&mut self, mut data: &[u8]) -> io::Result<usize> {
        let total = data.len();
        while !data.is_empty() {
            let take = (GZ_CHUNK - self.buffer.len()).min(data.len());
            self.buffer.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buffer.len() == GZ_CHUNK {
                self.send_chunk()?;
            }
        }
        Ok(total)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_tar_gz_parallel(
    output: &mut File,
    items: &[Item],
    level: i64,
    task: &Task<'_>,
) -> Result<()> {
    let workers = archive::thread_count().max(2);
    std::thread::scope(|scope| -> Result<()> {
        let (job_tx, job_rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(workers);
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (result_tx, result_rx) = mpsc::channel::<(u64, Result<Vec<u8>>)>();
        let writer = scope.spawn(move || -> Result<()> {
            let mut out = BufWriter::with_capacity(BUFFER, output);
            let mut next = 0u64;
            let mut ready: HashMap<u64, Result<Vec<u8>>> = HashMap::new();
            for (index, result) in result_rx {
                ready.insert(index, result);
                while let Some(result) = ready.remove(&next) {
                    let bytes = result?;
                    out.write_all(&bytes).map_err(err)?;
                    next += 1;
                }
            }
            if !ready.is_empty() {
                return Err("TAR.GZ 압축 결과가 불완전합니다.".into());
            }
            out.flush().map_err(err)?;
            Ok(())
        });
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let receiver = Arc::clone(&job_rx);
            let sender = result_tx.clone();
            handles.push(scope.spawn(move || loop {
                let job = {
                    let Ok(queue) = receiver.lock() else {
                        break;
                    };
                    queue.recv()
                };
                let Ok((index, data)) = job else {
                    break;
                };
                if let Err(error) = task.check() {
                    let _ = sender.send((index, Err(error)));
                    break;
                }
                let mut encoder = flate2::write::GzEncoder::new(
                    Vec::with_capacity(data.len() / 2 + 64),
                    flate2::Compression::new(level as u32),
                );
                let result = encoder
                    .write_all(&data)
                    .and_then(|()| encoder.finish())
                    .map_err(err);
                if sender.send((index, result)).is_err() {
                    break;
                }
            }));
        }
        drop(result_tx);
        drop(job_rx);
        let build = (|| -> Result<()> {
            let sink = GzChunkSink {
                sender: job_tx,
                buffer: Vec::with_capacity(GZ_CHUNK),
                index: 0,
            };
            let mut tar = tar::Builder::new(sink);
            append_tar_items(&mut tar, items, task)?;
            tar.finish().map_err(err)?;
            let mut sink = tar.into_inner().map_err(err)?;
            sink.send_chunk()
                .map_err(|error| format!("TAR.GZ를 기록하지 못했습니다: {error}"))?;
            Ok(())
        })();
        let mut worker_error = None;
        for handle in handles {
            if handle.join().is_err() && worker_error.is_none() {
                worker_error = Some("TAR.GZ 압축 작업 중 오류가 발생했습니다.".to_string());
            }
        }
        let written = writer
            .join()
            .map_err(|_| "TAR.GZ 작성 작업 중 오류가 발생했습니다.".to_string())?;
        build?;
        if let Some(error) = worker_error {
            return Err(error);
        }
        written?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sevenz_and_targz_round_trip_and_verify_sources() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("한글 원본");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("data.txt"), b"DalZip round trip\n").unwrap();
        fs::create_dir(source.join("empty")).unwrap();
        let cancel = AtomicBool::new(false);
        for format in ["7z", "tar.gz"] {
            let output = temp.path().join(format!("test.{format}"));
            archive::create_as(
                std::slice::from_ref(&source),
                &output,
                archive::CreateOptions {
                    level: 1,
                    format,
                    ..Default::default()
                },
                &cancel,
                &|_| {},
            )
            .unwrap();
            let info = inspect(&output, None, 1 << 20).unwrap();
            assert_eq!(info.entries.len(), 3);
            let result = extract(
                &output,
                temp.path(),
                None,
                1 << 20,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .unwrap();
            assert_eq!(
                fs::read(Path::new(&result.path).join("한글 원본/data.txt")).unwrap(),
                b"DalZip round trip\n"
            );
            crate::verification::verify_sources(
                std::slice::from_ref(&source),
                &output,
                None,
                &cancel,
                &|_| {},
            )
            .unwrap();
        }
    }
    #[test]
    fn encrypted_zip_and_sevenz_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("비밀자료");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), "암호 걸린 내용 ".repeat(2000)).unwrap();
        fs::write(source.join("b.txt"), b"second file").unwrap();
        fs::write(source.join("photo.jpg"), vec![3u8; 8192]).unwrap();
        let cancel = AtomicBool::new(false);
        for (label, format, level, zip_crypto) in [
            ("zip-aes", "zip", 1, false),
            ("zip-aes-store", "zip", 0, false),
            ("zip-zipcrypto", "zip", 1, true),
            ("zip-zipcrypto-store", "zip", 0, true),
            ("7z", "7z", 1, false),
            ("7z-store", "7z", 0, false),
        ] {
            let output = temp.path().join(format!("secret-{label}.{format}"));
            archive::create_as(
                std::slice::from_ref(&source),
                &output,
                archive::CreateOptions {
                    level,
                    format,
                    password: Some("달베어-암호"),
                    zip_crypto,
                    ..Default::default()
                },
                &cancel,
                &|_| {},
            )
            .unwrap();
            let info = inspect(&output, None, 1 << 24).unwrap();
            assert!(
                info.entries.iter().any(|entry| entry.encrypted),
                "{label} encrypted flag"
            );
            // 암호가 없으면 PASSWORD_REQUIRED로 거부합니다.
            assert_eq!(
                extract(
                    &output,
                    temp.path(),
                    None,
                    1 << 24,
                    &cancel,
                    &|_| {},
                    Placement::Separate,
                )
                .err()
                .unwrap(),
                PASSWORD_REQUIRED,
                "{label} without password"
            );
            // 틀린 암호는 PASSWORD_INCORRECT로 구분합니다.
            assert_eq!(
                extract(
                    &output,
                    temp.path(),
                    Some("틀린암호"),
                    1 << 24,
                    &cancel,
                    &|_| {},
                    Placement::Separate,
                )
                .err()
                .unwrap(),
                PASSWORD_INCORRECT,
                "{label} wrong password"
            );
            let out = extract(
                &output,
                temp.path(),
                Some("달베어-암호"),
                1 << 24,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .unwrap();
            let root = Path::new(&out.path);
            assert_eq!(
                fs::read(root.join("비밀자료/a.txt")).unwrap(),
                "암호 걸린 내용 ".repeat(2000).as_bytes(),
                "{label} a.txt"
            );
            assert_eq!(
                fs::read(root.join("비밀자료/b.txt")).unwrap(),
                b"second file",
                "{label} b.txt"
            );
            assert_eq!(
                fs::read(root.join("비밀자료/photo.jpg")).unwrap(),
                vec![3u8; 8192],
                "{label} photo.jpg"
            );
            if format == "zip" {
                // 병렬 AES ZIP도 중앙 디렉터리 메서드가 99(AES)로 유지되어야 합니다.
                let bytes = fs::read(&output).unwrap();
                let mut offset = 0usize;
                let mut aes_entries = 0usize;
                while let Some(position) = bytes[offset..]
                    .windows(4)
                    .position(|window| window == 0x0201_4b50u32.to_le_bytes())
                {
                    let start = offset + position;
                    let method = u16::from_le_bytes([bytes[start + 10], bytes[start + 11]]);
                    if method == 99 {
                        aes_entries += 1;
                    } else if !zip_crypto && method != 0 {
                        panic!("{label}: unexpected central method {method}");
                    }
                    offset = start + 4;
                }
                let file_count = info.entries.iter().filter(|entry| !entry.directory).count();
                assert_eq!(
                    aes_entries,
                    if zip_crypto { 0 } else { file_count },
                    "{label} central method"
                );
            }
            crate::verification::verify_sources(
                std::slice::from_ref(&source),
                &output,
                Some("달베어-암호"),
                &cancel,
                &|_| {},
            )
            .unwrap();
            fs::remove_dir_all(&out.path).unwrap();
        }
        // TAR.GZ는 암호 설정을 지원하지 않습니다.
        let tgz = temp.path().join("secret.tar.gz");
        assert!(archive::create_as(
            std::slice::from_ref(&source),
            &tgz,
            archive::CreateOptions {
                level: 1,
                format: "tar.gz",
                password: Some("암호"),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .err()
        .unwrap()
        .contains("암호"));
        assert!(!tgz.exists());
    }
    #[test]
    fn sevenz_header_encryption_and_single_file_mt() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("자료");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), "헤더 암호화 ".repeat(1000)).unwrap();
        fs::write(source.join("b.txt"), b"second").unwrap();
        let cancel = AtomicBool::new(false);
        // 헤더까지 암호화하면 목록 열기에도 암호가 필요합니다.
        let output = temp.path().join("header.7z");
        archive::create_as(
            std::slice::from_ref(&source),
            &output,
            archive::CreateOptions {
                level: 1,
                format: "7z",
                password: Some("헤더-암호"),
                encrypt_header: true,
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(
            inspect(&output, None, 1 << 24).err().unwrap(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            inspect(&output, Some("틀린암호"), 1 << 24).err().unwrap(),
            PASSWORD_INCORRECT
        );
        let info = inspect(&output, Some("헤더-암호"), 1 << 24).unwrap();
        assert_eq!(
            info.entries.iter().filter(|entry| !entry.directory).count(),
            2
        );
        let out = extract(
            &output,
            temp.path(),
            Some("헤더-암호"),
            1 << 24,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("자료/b.txt")).unwrap(),
            b"second"
        );
        // 8 MiB 이상 단일 파일은 LZMA2 청크 병렬(MT)로 압축합니다.
        let big = temp.path().join("big.txt");
        let line = "DalZip 7Z 병렬 압축 테스트 데이터 0123456789\n";
        let data = line.repeat((9 * 1024 * 1024) / line.len() + 1);
        fs::write(&big, &data).unwrap();
        let mt = temp.path().join("mt.7z");
        archive::create_as(
            std::slice::from_ref(&big),
            &mt,
            archive::CreateOptions {
                level: 1,
                format: "7z",
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        let info = inspect(&mt, None, 1 << 30).unwrap();
        assert_eq!(
            info.entries.iter().filter(|entry| !entry.directory).count(),
            1
        );
        let out = extract(
            &mt,
            temp.path(),
            None,
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("big.txt")).unwrap(),
            data.as_bytes()
        );
    }
    #[test]
    fn targz_parallel_members_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("parallel");
        fs::create_dir(&source).unwrap();
        let line = "DalZip TAR.GZ 병렬 멤버 압축 테스트 0123456789\n";
        let data = line.repeat((9 * 1024 * 1024) / line.len() + 1);
        fs::write(source.join("big.txt"), &data).unwrap();
        let output = temp.path().join("parallel.tar.gz");
        let cancel = AtomicBool::new(false);
        archive::create_as(
            std::slice::from_ref(&source),
            &output,
            archive::CreateOptions {
                level: 1,
                format: "tar.gz",
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        let bytes = fs::read(&output).unwrap();
        let members = bytes
            .windows(3)
            .filter(|window| *window == [0x1f, 0x8b, 0x08])
            .count();
        assert!(members >= 2, "expected multi-member gzip, found {members}");
        let out = extract(
            &output,
            temp.path(),
            None,
            1 << 30,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("parallel/big.txt")).unwrap(),
            data.as_bytes()
        );
    }
    #[test]
    fn targz_named_and_here_placements_publish_atomically() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("work");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("note.txt"), b"placement").unwrap();
        let cancel = AtomicBool::new(false);
        let output = temp.path().join("자료.tar.gz");
        archive::create_as(
            std::slice::from_ref(&source),
            &output,
            archive::CreateOptions {
                level: 1,
                format: "tar.gz",
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        let target = tempfile::tempdir().unwrap();
        let here = extract(
            &output,
            target.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Here,
        )
        .unwrap();
        assert_eq!(Path::new(&here.path), target.path().canonicalize().unwrap());
        assert_eq!(
            fs::read(target.path().join("work/note.txt")).unwrap(),
            b"placement"
        );
        assert!(extract(
            &output,
            target.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Here,
        )
        .is_err());
        assert_eq!(fs::read_dir(target.path()).unwrap().count(), 1);
        let named_target = tempfile::tempdir().unwrap();
        let named = extract(
            &output,
            named_target.path(),
            None,
            1 << 20,
            &cancel,
            &|_| {},
            Placement::Named,
        )
        .unwrap();
        assert_eq!(
            Path::new(&named.path).file_name().unwrap(),
            std::ffi::OsStr::new("자료")
        );
        assert_eq!(
            fs::read(Path::new(&named.path).join("work/note.txt")).unwrap(),
            b"placement"
        );
    }
    fn encode(data: &[u8], format: &str) -> Vec<u8> {
        match format {
            "gz" => {
                let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                w.write_all(data).unwrap();
                w.finish().unwrap()
            }
            "bz2" => {
                let mut w = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
                w.write_all(data).unwrap();
                w.finish().unwrap()
            }
            "xz" => {
                let mut w =
                    lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1))
                        .unwrap();
                w.write_all(data).unwrap();
                w.finish().unwrap()
            }
            "zst" => zstd::stream::encode_all(data, 1).unwrap(),
            _ => data.to_vec(),
        }
    }
    #[test]
    fn tar_and_all_stream_formats_are_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let payload = vec![b'D'; 8192];
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "data.bin", payload.as_slice())
            .unwrap();
        let tar = builder.into_inner().unwrap();
        for format in ["gz", "bz2", "xz", "zst", "tar"] {
            for is_tar in [false, true] {
                if format == "tar" && !is_tar {
                    continue;
                }
                let suffix = if is_tar && format != "tar" {
                    format!("tar.{format}")
                } else {
                    format.into()
                };
                let file = temp.path().join(format!("data.bin.{suffix}"));
                fs::write(&file, encode(if is_tar { &tar } else { &payload }, format)).unwrap();
                let result = extract(
                    &file,
                    temp.path(),
                    None,
                    1 << 20,
                    &cancel,
                    &|_| {},
                    Placement::Separate,
                )
                .unwrap();
                assert_eq!(
                    fs::read(Path::new(&result.path).join("data.bin")).unwrap(),
                    payload
                );
                assert!(extract(
                    &file,
                    temp.path(),
                    None,
                    100,
                    &cancel,
                    &|_| {},
                    Placement::Separate,
                )
                .is_err());
            }
        }
    }
    #[test]
    fn rar_plain_and_encrypted_streams() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        for (file, password, name, data) in [
            ("version.rar", None, "VERSION", "unrar-0.4.0"),
            (
                "encrypted.rar",
                Some("unrar"),
                ".gitignore",
                "target\nCargo.lock\n",
            ),
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests/fixtures")
                .join(file);
            let info = inspect(&path, None, 10000).unwrap();
            assert_eq!(info.entries.len(), 1);
            let result = extract(
                &path,
                temp.path(),
                password,
                10000,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .unwrap();
            assert_eq!(
                fs::read_to_string(Path::new(&result.path).join(name)).unwrap(),
                data
            );
        }
        let encrypted =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/encrypted.rar");
        assert_eq!(
            extract(
                &encrypted,
                temp.path(),
                None,
                10000,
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
                &encrypted,
                temp.path(),
                Some("틀린암호"),
                10000,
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
    fn tar_symlink_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("link.tar");
        let mut writer = tar::Builder::new(File::create(&path).unwrap());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_cksum();
        writer
            .append_link(&mut header, "link", "../outside")
            .unwrap();
        writer.finish().unwrap();
        assert!(extract(
            &path,
            temp.path(),
            None,
            1000,
            &AtomicBool::new(false),
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
    #[test]
    fn encrypted_sevenz_header_and_data() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("secret.7z");
        let mut writer = sevenz_rust2::ArchiveWriter::create(&path).unwrap();
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new("test-password".into()).into(),
            sevenz_rust2::encoder_options::Lzma2Options::from_level(1).into(),
        ]);
        writer.set_encrypt_header(true);
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file("secret.txt"),
                Some(b"checked payload".as_slice()),
            )
            .unwrap();
        writer.finish().unwrap();
        assert!(inspect(&path, None, 1000)
            .err()
            .unwrap()
            .contains("PASSWORD_REQUIRED"));
        let out = extract(
            &path,
            temp.path(),
            Some("test-password"),
            1000,
            &AtomicBool::new(false),
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("secret.txt")).unwrap(),
            b"checked payload"
        );
    }
    #[test]
    fn corrupted_stream_checksum_rolls_back() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.gz");
        let mut data = encode(b"checksum payload", "gz");
        let index = data.len() - 8;
        data[index] ^= 1;
        fs::write(&path, data).unwrap();
        assert!(extract(
            &path,
            temp.path(),
            None,
            1000,
            &AtomicBool::new(false),
            &|_| {},
            Placement::Separate,
        )
        .is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn additional_tar_formats_and_split_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("extra");
        fs::create_dir(&source).unwrap();
        let text = "DalZip 추가 TAR 포맷 테스트 데이터\n".repeat(2000);
        fs::write(source.join("data.txt"), &text).unwrap();
        let cancel = AtomicBool::new(false);
        for format in ["tar.zst", "tar.xz", "tar.bz2"] {
            let output = temp.path().join(format!("extra-{format}.{format}"));
            archive::create_as(
                std::slice::from_ref(&source),
                &output,
                archive::CreateOptions {
                    level: 1,
                    format,
                    ..Default::default()
                },
                &cancel,
                &|_| {},
            )
            .unwrap();
            let info = inspect(&output, None, 1 << 24).unwrap();
            assert!(!info.entries.is_empty());
            let out = extract(
                &output,
                temp.path(),
                None,
                1 << 24,
                &cancel,
                &|_| {},
                Placement::Separate,
            )
            .unwrap();
            assert_eq!(
                fs::read(Path::new(&out.path).join("extra/data.txt")).unwrap(),
                text.as_bytes(),
                "{format}"
            );
            let report = verify(&output, None, 1 << 24, NameEncoding::Auto).unwrap();
            assert!(report.ok, "{format}: {:?}", report.issues);
        }
        let random = temp.path().join("blob.bin");
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let data: Vec<u8> = (0..400_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        fs::write(&random, &data).unwrap();
        let split_base = temp.path().join("split.tar.zst");
        let outcome = archive::create_as(
            &[random],
            &split_base,
            archive::CreateOptions {
                level: 1,
                format: "tar.zst",
                split_size: Some(64 * 1024),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert!(outcome.parts >= 2);
        assert!(outcome.path.ends_with(".001"));
        let out = extract(
            Path::new(&outcome.path),
            temp.path(),
            None,
            1 << 24,
            &cancel,
            &|_| {},
            Placement::Separate,
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(&out.path).join("blob.bin")).unwrap(),
            data
        );
    }
    #[test]
    fn selected_extraction_works_for_targz_and_sevenz() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("pick");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), b"alpha").unwrap();
        fs::write(source.join("b.txt"), b"beta-data").unwrap();
        let cancel = AtomicBool::new(false);
        for format in ["tar.gz", "7z"] {
            let output = temp.path().join(format!("pick-{format}.{format}"));
            archive::create_as(
                std::slice::from_ref(&source),
                &output,
                archive::CreateOptions {
                    level: 1,
                    format,
                    ..Default::default()
                },
                &cancel,
                &|_| {},
            )
            .unwrap();
            let info = inspect(&output, None, 1 << 24).unwrap();
            let index = info
                .entries
                .iter()
                .position(|entry| entry.name.ends_with("b.txt"))
                .unwrap();
            let selected: HashSet<usize> = [index].into_iter().collect();
            let out = extract_with_options(
                &output,
                temp.path(),
                None,
                1 << 24,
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
            assert_eq!(out.files, 1, "{format}");
            assert_eq!(out.bytes, 9, "{format}");
            assert!(root.join("pick/b.txt").is_file(), "{format}");
            assert!(!root.join("pick/a.txt").exists(), "{format}");
        }
    }
    #[test]
    fn verify_detects_corruption_and_handles_passwords() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("verify");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("alpha.txt"), b"verify payload alpha").unwrap();
        fs::write(source.join("beta.txt"), b"verify payload beta").unwrap();
        let cancel = AtomicBool::new(false);
        let zip = temp.path().join("check.zip");
        archive::create_as(
            std::slice::from_ref(&source),
            &zip,
            archive::CreateOptions {
                level: 0,
                format: "zip",
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        let report = verify(&zip, None, 1 << 24, NameEncoding::Auto).unwrap();
        assert!(report.ok);
        assert_eq!(report.checked_files, 2);
        assert_eq!(report.checked_bytes, 39);
        let mut bytes = fs::read(&zip).unwrap();
        let position = bytes
            .windows(b"verify payload".len())
            .position(|window| window == b"verify payload")
            .unwrap();
        bytes[position] ^= 0xFF;
        let broken = temp.path().join("broken.zip");
        fs::write(&broken, bytes).unwrap();
        let report = verify(&broken, None, 1 << 24, NameEncoding::Auto).unwrap();
        assert!(!report.ok);
        assert!(!report.issues.is_empty());
        let encrypted = temp.path().join("secret.zip");
        archive::create_as(
            std::slice::from_ref(&source),
            &encrypted,
            archive::CreateOptions {
                level: 1,
                format: "zip",
                password: Some("right-password"),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(
            verify(&encrypted, None, 1 << 24, NameEncoding::Auto)
                .err()
                .unwrap(),
            PASSWORD_REQUIRED
        );
        assert_eq!(
            verify(&encrypted, Some("wrong"), 1 << 24, NameEncoding::Auto)
                .err()
                .unwrap(),
            PASSWORD_INCORRECT
        );
        assert!(
            verify(
                &encrypted,
                Some("right-password"),
                1 << 24,
                NameEncoding::Auto
            )
            .unwrap()
            .ok
        );
        let tgz = temp.path().join("check.tar.gz");
        archive::create_as(
            std::slice::from_ref(&source),
            &tgz,
            archive::CreateOptions {
                level: 1,
                format: "tar.gz",
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert!(verify(&tgz, None, 1 << 24, NameEncoding::Auto).unwrap().ok);
        let mut gz = fs::read(&tgz).unwrap();
        let last = gz.len() - 8;
        gz[last] ^= 1;
        let broken_tgz = temp.path().join("broken.tar.gz");
        fs::write(&broken_tgz, gz).unwrap();
        assert!(
            !verify(&broken_tgz, None, 1 << 24, NameEncoding::Auto)
                .unwrap()
                .ok
        );
        let sevenz = temp.path().join("check.7z");
        archive::create_as(
            &[source],
            &sevenz,
            archive::CreateOptions {
                level: 1,
                format: "7z",
                password: Some("right-password"),
                ..Default::default()
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(
            verify(&sevenz, Some("wrong"), 1 << 24, NameEncoding::Auto)
                .err()
                .unwrap(),
            PASSWORD_INCORRECT
        );
        assert!(
            verify(&sevenz, Some("right-password"), 1 << 24, NameEncoding::Auto)
                .unwrap()
                .ok
        );
    }
}
