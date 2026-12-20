use crate::archive::{
    ensure_rayon_pool, err, thread_count, verify_source, Item, Result, Task, BUFFER,
};
use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use hmac::{Hmac, Mac};
use rayon::prelude::*;
use sha1::Sha1;
use std::{
    fs::File,
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroize;
use zip::{write::FileOptions, ZipArchive, ZipWriter};

// 이미 압축된 데이터는 다시 deflate하지 않고 저장해 시간과 결과 크기를 모두 줄입니다.
fn is_precompressed(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "heif", "jxl", "mp4", "m4v", "mkv",
        "mov", "webm", "avi", "wmv", "flv", "mp3", "m4a", "aac", "ogg", "oga", "opus", "wma",
        "flac", "zip", "zipx", "7z", "rar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "lz4",
        "jar", "apk", "aab", "ipa", "epub", "docx", "xlsx", "pptx", "odt", "ods", "odp",
    ];
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| EXTENSIONS.contains(&value.to_ascii_lowercase().as_str()))
}
pub(crate) fn zip_options<'a>(
    path: Option<&Path>,
    level: i64,
    password: Option<&'a str>,
    zip_crypto: bool,
    zip_zstd: bool,
) -> FileOptions<'a, ()> {
    use zip::unstable::write::FileOptionsExt;
    let stored = level == 0 || path.is_some_and(is_precompressed);
    let options = FileOptions::default()
        .compression_method(if stored {
            zip::CompressionMethod::Stored
        } else if zip_zstd {
            zip::CompressionMethod::Zstd
        } else {
            zip::CompressionMethod::Deflated
        })
        .compression_level(if stored { None } else { Some(level) });
    match password {
        Some(password) if zip_crypto => options.with_deprecated_encryption(password.as_bytes()),
        Some(password) => options.with_aes_encryption(zip::AesMode::Aes256, password),
        None => options,
    }
}
// 파일이 여러 개면 파일 단위로 병렬 압축합니다. 이미 압축된 파일은 I/O 부담만 반영합니다.
pub(crate) fn compression_workers(
    items: &[Item],
    level: i64,
    password: Option<&str>,
    zip_crypto: bool,
) -> usize {
    // ZipCrypto는 단일 스트림으로 작성해 메타데이터 호환성을 보장합니다.
    if zip_crypto || (level == 0 && password.is_none()) {
        return 1;
    }
    let files = items.iter().filter(|item| !item.directory).count();
    let compressible = if level == 0 {
        files
    } else {
        items
            .iter()
            .filter(|item| !item.directory && !is_precompressed(&item.path))
            .count()
    };
    if files < 2 || compressible < 2 {
        return 1;
    }
    thread_count().min(files)
}
fn compression_ranges(items: &[Item], workers: usize, level: i64) -> Vec<Range<usize>> {
    let weights: Vec<u64> = items
        .iter()
        .map(|item| {
            if item.directory {
                0
            } else if level != 0 && is_precompressed(&item.path) {
                item.size / 16 + 1
            } else {
                item.size.saturating_add(1)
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
    items: &[Item],
    range: Range<usize>,
    level: i64,
    password: Option<&str>,
    zip_zstd: bool,
    parent: &Path,
    task: &Task<'_>,
) -> Result<ZipArchive<File>> {
    let file = tempfile::tempfile_in(parent).map_err(err)?;
    let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, file));
    let mut buffer = vec![0u8; BUFFER];
    for item in &items[range] {
        task.check()?;
        verify_source(item)?;
        if item.directory {
            writer
                .add_directory(
                    &item.name,
                    zip_options(None, level, password, false, zip_zstd),
                )
                .map_err(err)?;
            continue;
        }
        writer
            .start_file(
                item.name.as_str(),
                zip_options(Some(&item.path), level, password, false, zip_zstd)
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
    let mut inner = writer.finish().map_err(err)?;
    inner.flush().map_err(err)?;
    let mut file = inner.into_inner().map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    ZipArchive::new(file).map_err(err)
}
const PARALLEL_CHUNK: usize = 1024 * 1024;
// 단일 파일 병렬 압축. 필요하면 ZIP64로 확장합니다.
const PARALLEL_SINGLE_MIN: u64 = 8 * 1024 * 1024;
const ZIP64_THRESHOLD: u64 = u32::MAX as u64;
pub(crate) fn parallel_single_file(
    items: &[Item],
    level: i64,
    zip_crypto: bool,
    zip_zstd: bool,
) -> Option<&Item> {
    if level == 0 || zip_crypto || zip_zstd || thread_count() <= 1 {
        return None;
    }
    let mut found = None;
    for item in items {
        if item.directory {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(item);
    }
    let file = found?;
    if is_precompressed(&file.path) || file.size < PARALLEL_SINGLE_MIN {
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
fn write_u64(writer: &mut impl Write, value: u64) -> Result<()> {
    writer.write_all(&value.to_le_bytes()).map_err(err)
}
// raw deflate 최대 확장 한도입니다. 0xFFFFFFFF 경계 근처는 미리 ZIP64로 기록합니다.
fn deflate_bound(size: u64) -> u64 {
    size.saturating_add(size >> 12)
        .saturating_add(size >> 14)
        .saturating_add(size >> 25)
        .saturating_add(13)
}
fn zip_flags(name: &[u8]) -> u16 {
    if name.is_ascii() {
        0
    } else {
        0x0800
    }
}
fn zip64_extra_field(
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    offset: Option<u64>,
) -> Vec<u8> {
    let count = usize::from(uncompressed.is_some())
        + usize::from(compressed.is_some())
        + usize::from(offset.is_some());
    if count == 0 {
        return Vec::new();
    }
    let mut extra = Vec::with_capacity(4 + count * 8);
    extra.extend_from_slice(&0x0001u16.to_le_bytes());
    extra.extend_from_slice(&((count * 8) as u16).to_le_bytes());
    if let Some(value) = uncompressed {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    if let Some(value) = compressed {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    if let Some(value) = offset {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    extra
}
struct ZipEntryMeta<'a> {
    name: &'a [u8],
    directory: bool,
    offset: u64,
    crc: u32,
    compressed: u64,
    uncompressed: u64,
    zip64: bool,
    aes: bool,
    version_needed: u16,
}
fn aes_extra_field() -> [u8; 11] {
    // WinZip AE-2, AES-256, 실제 압축 방식은 Deflate(8)입니다.
    let mut extra = [0u8; 11];
    extra[0..2].copy_from_slice(&0x9901u16.to_le_bytes());
    extra[2..4].copy_from_slice(&7u16.to_le_bytes());
    extra[4..6].copy_from_slice(&2u16.to_le_bytes());
    extra[6..8].copy_from_slice(b"AE");
    extra[8] = 3;
    extra[9..11].copy_from_slice(&8u16.to_le_bytes());
    extra
}
// WinZip AES-256: PBKDF2-HMAC-SHA1(1000) 키 유도와 리틀엔디언 카운터 AES-CTR입니다.
struct ZipAesWriter {
    cipher: aes::Aes256,
    hmac: Hmac<Sha1>,
    salt: [u8; 16],
    verify: [u8; 2],
}
impl ZipAesWriter {
    fn new(password: &str, salt: [u8; 16]) -> Result<Self> {
        let mut derived = [0u8; 66];
        pbkdf2::pbkdf2::<Hmac<Sha1>>(password.as_bytes(), &salt, 1000, &mut derived)
            .map_err(err)?;
        let cipher = aes::Aes256::new(GenericArray::from_slice(&derived[..32]));
        let hmac = <Hmac<Sha1> as Mac>::new_from_slice(&derived[32..64]).map_err(err)?;
        let verify = [derived[64], derived[65]];
        derived.zeroize();
        Ok(Self {
            cipher,
            hmac,
            salt,
            verify,
        })
    }
    fn prefix(&self) -> [u8; 18] {
        let mut prefix = [0u8; 18];
        prefix[..16].copy_from_slice(&self.salt);
        prefix[16..].copy_from_slice(&self.verify);
        prefix
    }
    fn crypt(&self, offset: u64, data: &mut [u8]) {
        let mut counter = 1u128 + (offset / 16) as u128;
        let mut block_offset = (offset % 16) as usize;
        let mut position = 0usize;
        while position < data.len() {
            let mut block = GenericArray::from(counter.to_le_bytes());
            self.cipher.encrypt_block(&mut block);
            let count = (16 - block_offset).min(data.len() - position);
            for index in 0..count {
                data[position + index] ^= block[block_offset + index];
            }
            position += count;
            block_offset = 0;
            counter += 1;
        }
    }
    fn authenticate(&mut self, ciphertext: &[u8]) {
        self.hmac.update(ciphertext);
    }
    fn finish(self) -> [u8; 10] {
        let digest = self.hmac.finalize().into_bytes();
        let mut auth = [0u8; 10];
        auth.copy_from_slice(&digest[..10]);
        auth
    }
}
fn write_zip_local_header(
    writer: &mut impl Write,
    name: &[u8],
    version: u16,
    method: u16,
    zip64: bool,
    aes: bool,
) -> Result<()> {
    let extra_len = u16::from(zip64) * 20 + u16::from(aes) * 11;
    write_u32(writer, 0x0403_4b50)?;
    write_u16(writer, version)?;
    write_u16(writer, zip_flags(name) | u16::from(aes))?;
    write_u16(writer, method)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0x0021)?;
    write_u32(writer, 0)?;
    if zip64 {
        write_u32(writer, 0xFFFF_FFFF)?;
        write_u32(writer, 0xFFFF_FFFF)?;
    } else {
        write_u32(writer, 0)?;
        write_u32(writer, 0)?;
    }
    write_u16(writer, name.len() as u16)?;
    write_u16(writer, extra_len)?;
    writer.write_all(name).map_err(err)?;
    if zip64 {
        write_u16(writer, 0x0001)?;
        write_u16(writer, 16)?;
        write_u64(writer, 0)?;
        write_u64(writer, 0)?;
    }
    if aes {
        writer.write_all(&aes_extra_field()).map_err(err)?;
    }
    Ok(())
}
fn write_zip_central_header(writer: &mut impl Write, entry: &ZipEntryMeta<'_>) -> Result<u64> {
    let uncompressed_extra =
        (entry.zip64 || entry.uncompressed >= ZIP64_THRESHOLD).then_some(entry.uncompressed);
    let compressed_extra =
        (entry.zip64 || entry.compressed >= ZIP64_THRESHOLD).then_some(entry.compressed);
    let offset_extra = (entry.offset >= ZIP64_THRESHOLD).then_some(entry.offset);
    let mut extra = zip64_extra_field(uncompressed_extra, compressed_extra, offset_extra);
    if entry.aes {
        extra.extend_from_slice(&aes_extra_field());
    }
    let method: u16 = if entry.aes {
        99
    } else if entry.directory {
        0
    } else {
        8
    };
    write_u32(writer, 0x0201_4b50)?;
    write_u16(writer, 0x0300 | entry.version_needed)?;
    write_u16(writer, entry.version_needed)?;
    write_u16(writer, zip_flags(entry.name) | u16::from(entry.aes))?;
    write_u16(writer, method)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0x0021)?;
    write_u32(writer, entry.crc)?;
    write_u32(writer, entry.compressed.min(ZIP64_THRESHOLD) as u32)?;
    write_u32(writer, entry.uncompressed.min(ZIP64_THRESHOLD) as u32)?;
    write_u16(writer, entry.name.len() as u16)?;
    write_u16(writer, extra.len() as u16)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u16(writer, 0)?;
    write_u32(
        writer,
        if entry.directory {
            0o040755 << 16
        } else {
            0o100644 << 16
        },
    )?;
    write_u32(writer, entry.offset.min(ZIP64_THRESHOLD) as u32)?;
    writer.write_all(entry.name).map_err(err)?;
    writer.write_all(&extra).map_err(err)?;
    Ok(46 + entry.name.len() as u64 + extra.len() as u64)
}
pub(crate) fn write_zip_single_parallel(
    items: &[Item],
    tmp: &mut tempfile::NamedTempFile,
    level: i64,
    task: &Task<'_>,
    force_zip64: bool,
    password: Option<&str>,
) -> Result<()> {
    let window = thread_count().max(1);
    ensure_rayon_pool();
    let mut writer = BufWriter::with_capacity(BUFFER, tmp.as_file_mut());
    let mut position = 0u64;
    let mut entries: Vec<ZipEntryMeta<'_>> = Vec::new();
    // 디렉터리 이름은 ZIP 규칙대로 '/'로 끝냅니다.
    let mut zip_names: Vec<Vec<u8>> = Vec::with_capacity(items.len());
    for item in items {
        let mut name = item.name.as_bytes().to_vec();
        if item.directory && !name.ends_with(b"/") {
            name.push(b'/');
        }
        zip_names.push(name);
    }
    for (index, item) in items.iter().enumerate() {
        task.check()?;
        verify_source(item)?;
        let name = zip_names[index].as_slice();
        if name.len() > u16::MAX as usize {
            return Err("파일 이름이 너무 깁니다.".into());
        }
        if item.directory {
            let offset = position;
            write_zip_local_header(&mut writer, name, 20, 0, false, false)?;
            position += 30 + name.len() as u64;
            entries.push(ZipEntryMeta {
                name,
                directory: true,
                offset,
                crc: 0,
                compressed: 0,
                uncompressed: 0,
                zip64: false,
                aes: false,
                version_needed: 20,
            });
            continue;
        }
        let size = item.size;
        let aes = password.is_some();
        let zip64 = force_zip64
            || deflate_bound(size).saturating_add(if aes { 28 } else { 0 }) >= ZIP64_THRESHOLD;
        let version = if aes {
            51
        } else if zip64 {
            45
        } else {
            20
        };
        let offset = position;
        write_zip_local_header(
            &mut writer,
            name,
            version,
            if aes { 99 } else { 8 },
            zip64,
            aes,
        )?;
        let header_extra = (if zip64 { 20 } else { 0 }) + (if aes { 11 } else { 0 });
        position += 30 + name.len() as u64 + header_extra;
        let mut zip_aes = match password {
            Some(password) => {
                let mut salt = [0u8; 16];
                getrandom::fill(&mut salt)
                    .map_err(|error| format!("암호화 난수를 만들지 못했습니다: {error}"))?;
                let aes_writer = ZipAesWriter::new(password, salt)?;
                writer.write_all(&aes_writer.prefix()).map_err(err)?;
                position += 18;
                Some(aes_writer)
            }
            None => None,
        };
        let mut crc = crc32fast::Hasher::new();
        let mut compressed_total = 0u64;
        let mut uncompressed_total = 0u64;
        let total_chunks = size.div_ceil(PARALLEL_CHUNK as u64);
        let source_path = &item.path;
        let item_name = &item.name;
        std::thread::scope(|scope| -> Result<()> {
            // 읽기 스레드가 다음 배치를 미리 읽어 압축·쓰기와 겹칩니다.
            let (sender, receiver) =
                std::sync::mpsc::sync_channel::<Result<Vec<(Vec<u8>, bool)>>>(2);
            let reader = std::thread::Builder::new()
                .name("dalzip-read".into())
                .spawn_scoped(scope, move || -> Result<()> {
                    let mut input = File::open(source_path).map_err(err)?;
                    let mut next_chunk = 0u64;
                    while next_chunk < total_chunks {
                        task.check()?;
                        let batch_end = (next_chunk + window as u64).min(total_chunks);
                        let mut batch = Vec::with_capacity((batch_end - next_chunk) as usize);
                        for chunk_index in next_chunk..batch_end {
                            task.check()?;
                            let chunk_offset = chunk_index * PARALLEL_CHUNK as u64;
                            let length = (size - chunk_offset).min(PARALLEL_CHUNK as u64) as usize;
                            let mut data = vec![0u8; length];
                            if let Err(error) = input.read_exact(&mut data) {
                                let message = format!(
                                    "압축 중 원본 파일이 변경되었습니다: {item_name} ({error})"
                                );
                                let _ = sender.send(Err(message.clone()));
                                return Err(message);
                            }
                            batch.push((data, chunk_index + 1 == total_chunks));
                        }
                        if sender.send(Ok(batch)).is_err() {
                            return Ok(());
                        }
                        next_chunk = batch_end;
                    }
                    let mut probe = [0u8; 1];
                    if input.read(&mut probe).map_err(err)? != 0 {
                        let message = format!("압축 중 원본 파일이 변경되었습니다: {item_name}");
                        let _ = sender.send(Err(message.clone()));
                        return Err(message);
                    }
                    Ok(())
                })
                .map_err(err)?;
            loop {
                let batch = match receiver.recv() {
                    Ok(Ok(batch)) => batch,
                    Ok(Err(error)) => return Err(error),
                    Err(std::sync::mpsc::RecvError) => break,
                };
                for (data, _) in &batch {
                    crc.update(data);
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
                    let mut bytes = result?;
                    if let Some(aes_writer) = zip_aes.as_mut() {
                        aes_writer.crypt(compressed_total, &mut bytes);
                        aes_writer.authenticate(&bytes);
                    }
                    writer.write_all(&bytes).map_err(err)?;
                    compressed_total += bytes.len() as u64;
                    uncompressed_total += length as u64;
                    position += bytes.len() as u64;
                    task.advance(length as u64, item_name);
                }
            }
            match reader.join() {
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("압축 읽기 작업 중 오류가 발생했습니다.".into()),
            }
        })?;
        if uncompressed_total != size {
            return Err(format!("압축 중 원본 파일이 변경되었습니다: {}", item.name));
        }
        if let Some(aes_writer) = zip_aes.take() {
            let auth = aes_writer.finish();
            writer.write_all(&auth).map_err(err)?;
            position += 10;
        }
        verify_source(item)?;
        let stored_compressed = compressed_total + if aes { 28 } else { 0 };
        if !zip64 && stored_compressed >= ZIP64_THRESHOLD {
            return Err("압축 결과가 ZIP 크기 한도를 초과했습니다.".into());
        }
        let crc = crc.finalize();
        // 로컬 헤더의 CRC·크기 필드를 실제 값으로 채웁니다. AE-2는 CRC를 0으로 둡니다.
        if aes {
            if zip64 {
                let extra_start = offset + 30 + name.len() as u64 + 4;
                writer.seek(SeekFrom::Start(extra_start)).map_err(err)?;
                write_u64(&mut writer, uncompressed_total)?;
                write_u64(&mut writer, stored_compressed)?;
            } else {
                writer.seek(SeekFrom::Start(offset + 18)).map_err(err)?;
                write_u32(&mut writer, stored_compressed as u32)?;
                write_u32(&mut writer, uncompressed_total as u32)?;
            }
        } else {
            writer.seek(SeekFrom::Start(offset + 14)).map_err(err)?;
            write_u32(&mut writer, crc)?;
            if zip64 {
                let extra_start = offset + 30 + name.len() as u64 + 4;
                writer.seek(SeekFrom::Start(extra_start)).map_err(err)?;
                write_u64(&mut writer, uncompressed_total)?;
                write_u64(&mut writer, stored_compressed)?;
            } else {
                write_u32(&mut writer, stored_compressed as u32)?;
                write_u32(&mut writer, uncompressed_total as u32)?;
            }
        }
        writer.seek(SeekFrom::Start(position)).map_err(err)?;
        entries.push(ZipEntryMeta {
            name,
            directory: false,
            offset,
            crc: if aes { 0 } else { crc },
            compressed: stored_compressed,
            uncompressed: uncompressed_total,
            zip64,
            aes,
            version_needed: version,
        });
    }
    let central_offset = position;
    for entry in &entries {
        position += write_zip_central_header(&mut writer, entry)?;
    }
    let central_size = position - central_offset;
    let count = entries.len();
    let zip64_footer = force_zip64
        || count > u16::MAX as usize
        || central_offset >= ZIP64_THRESHOLD
        || central_size >= ZIP64_THRESHOLD;
    if zip64_footer {
        let version = entries
            .iter()
            .map(|entry| entry.version_needed)
            .max()
            .unwrap_or(10)
            .max(if force_zip64 { 45 } else { 10 });
        write_u32(&mut writer, 0x0606_4b50)?;
        write_u64(&mut writer, 44)?;
        write_u16(&mut writer, version)?;
        write_u16(&mut writer, version)?;
        write_u32(&mut writer, 0)?;
        write_u32(&mut writer, 0)?;
        write_u64(&mut writer, count as u64)?;
        write_u64(&mut writer, count as u64)?;
        write_u64(&mut writer, central_size)?;
        write_u64(&mut writer, central_offset)?;
        write_u32(&mut writer, 0x0706_4b50)?;
        write_u32(&mut writer, 0)?;
        write_u64(&mut writer, central_offset + central_size)?;
        write_u32(&mut writer, 1)?;
    }
    write_u32(&mut writer, 0x0605_4b50)?;
    write_u16(&mut writer, 0)?;
    write_u16(&mut writer, 0)?;
    write_u16(&mut writer, count.min(u16::MAX as usize) as u16)?;
    write_u16(&mut writer, count.min(u16::MAX as usize) as u16)?;
    write_u32(&mut writer, central_size.min(ZIP64_THRESHOLD) as u32)?;
    write_u32(&mut writer, central_offset.min(ZIP64_THRESHOLD) as u32)?;
    write_u16(&mut writer, 0)?;
    writer.flush().map_err(err)?;
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_zip_parallel(
    items: &[Item],
    parent: &Path,
    tmp: &mut tempfile::NamedTempFile,
    level: i64,
    password: Option<&str>,
    zip_zstd: bool,
    task: &Task<'_>,
    cancel: &AtomicBool,
) -> Result<()> {
    let workers = compression_workers(items, level, password, false);
    let ranges = compression_ranges(items, workers, level);
    let archives = std::thread::scope(
        |scope| -> std::result::Result<Vec<ZipArchive<File>>, String> {
            let mut handles = Vec::with_capacity(ranges.len());
            for range in ranges {
                handles.push(
                    std::thread::Builder::new()
                        .name("dalzip-compress".into())
                        .spawn_scoped(scope, move || {
                            write_zip_worker(items, range, level, password, zip_zstd, parent, task)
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
        },
    )?;
    // 작업별 ZIP을 압축된 그대로 복사해 원래 항목 순서를 유지합니다.
    let mut writer = ZipWriter::new(BufWriter::with_capacity(BUFFER, tmp.as_file_mut()));
    if password.is_some() || zip_zstd {
        // AES·Zstd 엔트리는 raw copy로 중앙 디렉터리의 메서드와 extra field를 정확히 유지합니다.
        for mut archive in archives {
            for index in 0..archive.len() {
                task.check()?;
                let entry = archive.by_index_raw(index).map_err(err)?;
                writer.raw_copy_file(entry).map_err(err)?;
            }
        }
    } else {
        for archive in archives {
            task.check()?;
            writer.merge_archive(archive).map_err(err)?;
        }
    }
    let mut inner = writer.finish().map_err(err)?;
    inner.flush().map_err(err)?;
    Ok(())
}
