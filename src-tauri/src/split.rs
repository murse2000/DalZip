use crate::archive::{err, Result, BUFFER};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const MIN_SPLIT_SIZE: u64 = 64 * 1024;
const MAX_PARTS: u32 = 9999;

pub fn part_path(base: &Path, index: u32) -> PathBuf {
    let mut name: OsString = base.as_os_str().to_owned();
    name.push(format!(".{index:03}"));
    PathBuf::from(name)
}

// `.001`, `.002`처럼 세 자리 이상 숫자 확장자를 가진 파일의 분할 번호를 읽습니다.
pub fn part_index(path: &Path) -> Option<u32> {
    let extension = path.extension()?.to_str()?;
    if extension.len() < 3 || !extension.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    extension.parse::<u32>().ok().filter(|value| *value > 0)
}

pub fn split_file(
    source: &mut File,
    base: &Path,
    split_size: u64,
    cancel: &AtomicBool,
) -> Result<Vec<PathBuf>> {
    if split_size < MIN_SPLIT_SIZE {
        return Err(format!(
            "분할 크기는 최소 {} KiB 이상이어야 합니다.",
            MIN_SPLIT_SIZE / 1024
        ));
    }
    let parent = base.parent().ok_or("분할 파일을 저장할 폴더가 없습니다.")?;
    source.seek(SeekFrom::Start(0)).map_err(err)?;
    let mut reader = BufReader::with_capacity(BUFFER, source);
    let mut buffer = vec![0u8; BUFFER];
    let mut pending = Vec::new();
    let mut first = true;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("작업을 취소했습니다.".into());
        }
        let mut part = tempfile::NamedTempFile::new_in(parent).map_err(err)?;
        let mut written = 0u64;
        while written < split_size {
            let want = (split_size - written).min(BUFFER as u64) as usize;
            let count = reader.read(&mut buffer[..want]).map_err(err)?;
            if count == 0 {
                break;
            }
            part.write_all(&buffer[..count]).map_err(err)?;
            written += count as u64;
        }
        if written == 0 && !first {
            break;
        }
        part.as_file().sync_all().map_err(err)?;
        pending.push(part);
        first = false;
        if written < split_size {
            break;
        }
        if pending.len() >= MAX_PARTS as usize {
            return Err("분할 볼륨 개수가 너무 많습니다.".into());
        }
    }
    let mut created = Vec::with_capacity(pending.len());
    for (index, part) in pending.into_iter().enumerate() {
        let target = part_path(base, index as u32 + 1);
        match part.persist_noclobber(&target) {
            Ok(_) => created.push(target),
            Err(error) => {
                for path in &created {
                    let _ = fs::remove_file(path);
                }
                return Err(format!(
                    "분할 파일을 저장하지 못했습니다: {} ({})",
                    target.display(),
                    error.error
                ));
            }
        }
    }
    Ok(created)
}

// 분할 볼륨을 하나의 임시 파일로 이어 붙여 기존 형식별 리더가 그대로 읽게 합니다.
pub struct ResolvedArchive {
    pub path: PathBuf,
    pub archive_size: u64,
    pub parts: usize,
    _temp: Option<tempfile::TempDir>,
}

impl ResolvedArchive {
    pub fn open(path: &Path) -> Result<Self> {
        let Some(index) = part_index(path) else {
            let size = fs::metadata(path).map_err(err)?.len();
            return Ok(Self {
                path: path.to_path_buf(),
                archive_size: size,
                parts: 1,
                _temp: None,
            });
        };
        if index != 1 {
            return Err("분할 압축 파일은 첫 번째 .001 볼륨을 선택하세요.".into());
        }
        let base = path.with_extension("");
        let temp = tempfile::tempdir().map_err(err)?;
        let joined = temp
            .path()
            .join(base.file_name().ok_or("분할 압축 파일 이름이 없습니다.")?);
        let mut output = BufWriter::with_capacity(BUFFER, File::create(&joined).map_err(err)?);
        let mut parts = 0u32;
        let mut total = 0u64;
        loop {
            let part = part_path(&base, parts + 1);
            if !part.exists() {
                if part_path(&base, parts + 2).exists() {
                    return Err(format!("분할 볼륨이 누락되었습니다: {}", part.display()));
                }
                break;
            }
            let mut input = BufReader::with_capacity(BUFFER, File::open(&part).map_err(err)?);
            let length = input.get_ref().metadata().map_err(err)?.len();
            io::copy(&mut input, &mut output).map_err(err)?;
            total = total.checked_add(length).ok_or("분할 압축 크기 오버플로")?;
            parts += 1;
            if parts > MAX_PARTS {
                return Err("분할 볼륨 개수가 너무 많습니다.".into());
            }
        }
        if parts == 0 {
            return Err("분할 볼륨을 찾을 수 없습니다.".into());
        }
        output.flush().map_err(err)?;
        Ok(Self {
            path: joined,
            archive_size: total,
            parts: parts as usize,
            _temp: Some(temp),
        })
    }
}
