use dalzip_lib::{
    archive::{self, CreateOptions, ExtractOptions, NameEncoding, Placement},
    formats,
};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

enum CliError {
    Usage(String),
    Run(String),
}
impl From<String> for CliError {
    fn from(value: String) -> Self {
        Self::Run(value)
    }
}

fn usage() {
    println!(
        r#"DalZip CLI {}

사용법:
  dalzip-cli inspect <archive> [--password <값>|--password-stdin] [--encoding auto|cp949|shift_jis] [--limit-gib N] [--json]
  dalzip-cli extract <archive> [--output <폴더>] [--layout separate|here|named] [--password ...] [--encoding ...] [--limit-gib N] [--json]
  dalzip-cli create <출력.zip|.7z|.tar.gz|.tar.zst|.tar.xz|.tar.bz2> <입력...> [--format ...] [--level 0|1|6|9]
                     [--password ...|--password-stdin] [--zip-zstd] [--zip-crypto] [--encrypt-header] [--split-mb N] [--json]
  dalzip-cli verify <archive> [--password ...|--password-stdin] [--encoding ...] [--limit-gib N] [--json]

비밀번호는 --password, --password-stdin(한 줄 입력), 또는 DALZIP_PASSWORD 환경변수로 전달할 수 있습니다.
분할 압축 파일은 첫 번째 .001 볼륨을 지정하세요."#,
        env!("CARGO_PKG_VERSION")
    );
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, CliError> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| CliError::Usage(format!("{flag} 값이 필요합니다.")))
}

fn parse_number<T: std::str::FromStr>(value: &str, label: &str) -> Result<T, CliError> {
    value
        .parse()
        .map_err(|_| CliError::Usage(format!("{label} 값이 올바르지 않습니다: {value}")))
}

fn password(explicit: Option<String>, from_stdin: bool) -> Result<Option<String>, CliError> {
    let value = if from_stdin {
        let mut line = String::new();
        io::stdin().read_line(&mut line).map_err(|error| {
            CliError::Run(format!("표준입력에서 암호를 읽지 못했습니다: {error}"))
        })?;
        Some(line.trim_end_matches(['\r', '\n']).to_string())
    } else if explicit.is_some() {
        explicit
    } else {
        std::env::var("DALZIP_PASSWORD").ok()
    };
    Ok(value.filter(|value| !value.is_empty()))
}

fn encoding(value: Option<&str>) -> Result<NameEncoding, CliError> {
    NameEncoding::parse(value).map_err(CliError::Run)
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), CliError> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|error| CliError::Run(error.to_string()))?
    );
    Ok(())
}

fn command_inspect(args: &[String]) -> Result<i32, CliError> {
    let mut archive_path: Option<String> = None;
    let mut password_value = None;
    let mut password_stdin = false;
    let mut encoding_value = None;
    let mut limit_gib = 20u64;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--password" => password_value = Some(take_value(args, &mut index, "--password")?),
            "--password-stdin" => password_stdin = true,
            "--encoding" => encoding_value = Some(take_value(args, &mut index, "--encoding")?),
            "--limit-gib" => {
                limit_gib =
                    parse_number(&take_value(args, &mut index, "--limit-gib")?, "--limit-gib")?
            }
            "--json" => json = true,
            "--help" | "-h" => {
                usage();
                return Ok(0);
            }
            value if value.starts_with('-') => {
                return Err(CliError::Usage(format!("알 수 없는 옵션입니다: {value}")))
            }
            value if archive_path.is_none() => archive_path = Some(value.to_owned()),
            value => return Err(CliError::Usage(format!("불필요한 인자입니다: {value}"))),
        }
        index += 1;
    }
    let archive_path =
        archive_path.ok_or_else(|| CliError::Usage("inspect할 압축 파일을 지정하세요.".into()))?;
    let password_value = password(password_value, password_stdin)?;
    let info = formats::inspect_with_encoding(
        &PathBuf::from(&archive_path),
        password_value.as_deref(),
        limit_gib * 1024 * 1024 * 1024,
        encoding(encoding_value.as_deref())?,
    )?;
    if json {
        print_json(&info)?;
    } else {
        println!(
            "{} · {}개 항목 · 압축 {}바이트 · 원본 {}바이트",
            info.format,
            info.entries.len(),
            info.archive_size,
            info.total_size
        );
        for entry in &info.entries {
            println!(
                "{}\t{}\t{}",
                if entry.directory { "D" } else { "F" },
                entry.size,
                entry.name
            );
        }
    }
    Ok(0)
}

fn command_verify(args: &[String]) -> Result<i32, CliError> {
    let mut archive_path: Option<String> = None;
    let mut password_value = None;
    let mut password_stdin = false;
    let mut encoding_value = None;
    let mut limit_gib = 20u64;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--password" => password_value = Some(take_value(args, &mut index, "--password")?),
            "--password-stdin" => password_stdin = true,
            "--encoding" => encoding_value = Some(take_value(args, &mut index, "--encoding")?),
            "--limit-gib" => {
                limit_gib =
                    parse_number(&take_value(args, &mut index, "--limit-gib")?, "--limit-gib")?
            }
            "--json" => json = true,
            "--help" | "-h" => {
                usage();
                return Ok(0);
            }
            value if value.starts_with('-') => {
                return Err(CliError::Usage(format!("알 수 없는 옵션입니다: {value}")))
            }
            value if archive_path.is_none() => archive_path = Some(value.to_owned()),
            value => return Err(CliError::Usage(format!("불필요한 인자입니다: {value}"))),
        }
        index += 1;
    }
    let archive_path =
        archive_path.ok_or_else(|| CliError::Usage("검사할 압축 파일을 지정하세요.".into()))?;
    let password_value = password(password_value, password_stdin)?;
    let report = formats::verify(
        &PathBuf::from(&archive_path),
        password_value.as_deref(),
        limit_gib * 1024 * 1024 * 1024,
        encoding(encoding_value.as_deref())?,
    )?;
    if json {
        print_json(&report)?;
    } else {
        println!(
            "{} · 검사 {}개 파일 · {}바이트 · {}",
            report.format,
            report.checked_files,
            report.checked_bytes,
            if report.ok { "정상" } else { "문제 발견" }
        );
        for issue in &report.issues {
            println!("손상\t{}\t{}", issue.name, issue.error);
        }
    }
    Ok(if report.ok { 0 } else { 1 })
}

fn command_extract(args: &[String]) -> Result<i32, CliError> {
    let mut archive_path: Option<String> = None;
    let mut output: Option<String> = None;
    let mut layout = "separate".to_owned();
    let mut password_value = None;
    let mut password_stdin = false;
    let mut encoding_value = None;
    let mut limit_gib = 20u64;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--output" | "-o" => output = Some(take_value(args, &mut index, "--output")?),
            "--layout" => layout = take_value(args, &mut index, "--layout")?,
            "--password" => password_value = Some(take_value(args, &mut index, "--password")?),
            "--password-stdin" => password_stdin = true,
            "--encoding" => encoding_value = Some(take_value(args, &mut index, "--encoding")?),
            "--limit-gib" => {
                limit_gib =
                    parse_number(&take_value(args, &mut index, "--limit-gib")?, "--limit-gib")?
            }
            "--json" => json = true,
            "--help" | "-h" => {
                usage();
                return Ok(0);
            }
            value if value.starts_with('-') => {
                return Err(CliError::Usage(format!("알 수 없는 옵션입니다: {value}")))
            }
            value if archive_path.is_none() => archive_path = Some(value.to_owned()),
            value => return Err(CliError::Usage(format!("불필요한 인자입니다: {value}"))),
        }
        index += 1;
    }
    let archive_path =
        archive_path.ok_or_else(|| CliError::Usage("해제할 압축 파일을 지정하세요.".into()))?;
    if !(1..=2048).contains(&limit_gib) {
        return Err(CliError::Usage("--limit-gib는 1~2048이어야 합니다.".into()));
    }
    let archive = PathBuf::from(&archive_path);
    let placement = match layout.as_str() {
        "separate" => Placement::Separate,
        "here" => Placement::Here,
        "named" => Placement::Named,
        other => {
            return Err(CliError::Usage(format!(
                "알 수 없는 해제 방식입니다: {other} (separate, here, named)"
            )))
        }
    };
    let destination = match placement {
        Placement::Separate => {
            let path = output
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            std::fs::create_dir_all(&path).map_err(|error| {
                CliError::Run(format!("출력 폴더를 만들지 못했습니다: {error}"))
            })?;
            path
        }
        Placement::Here | Placement::Named => archive
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let password_value = password(password_value, password_stdin)?;
    let cancel = AtomicBool::new(false);
    let outcome = formats::extract_with_options(
        &archive,
        &destination,
        password_value.as_deref(),
        limit_gib * 1024 * 1024 * 1024,
        &cancel,
        &|_| {},
        placement,
        ExtractOptions {
            encoding: encoding(encoding_value.as_deref())?,
            selected: None,
        },
    )?;
    if json {
        print_json(&outcome)?;
    } else {
        println!(
            "해제 완료: {} ({}개 파일, {}바이트, {:.2}초)",
            outcome.path, outcome.files, outcome.bytes, outcome.seconds
        );
    }
    Ok(0)
}

fn output_format(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    for (suffix, format) in [
        (".tar.gz", "tar.gz"),
        (".tgz", "tar.gz"),
        (".tar.zst", "tar.zst"),
        (".tar.xz", "tar.xz"),
        (".tar.bz2", "tar.bz2"),
        (".tbz2", "tar.bz2"),
        (".7z", "7z"),
        (".zip", "zip"),
    ] {
        if lower.ends_with(suffix) {
            return format.to_owned();
        }
    }
    "zip".into()
}

fn command_create(args: &[String]) -> Result<i32, CliError> {
    let mut positional: Vec<String> = Vec::new();
    let mut format: Option<String> = None;
    let mut level = 1i64;
    let mut password_value = None;
    let mut password_stdin = false;
    let mut zip_crypto = false;
    let mut zip_zstd = false;
    let mut encrypt_header = false;
    let mut split_mb: Option<u64> = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--format" => format = Some(take_value(args, &mut index, "--format")?),
            "--level" => {
                level = parse_number(&take_value(args, &mut index, "--level")?, "--level")?
            }
            "--password" => password_value = Some(take_value(args, &mut index, "--password")?),
            "--password-stdin" => password_stdin = true,
            "--zip-crypto" => zip_crypto = true,
            "--zip-zstd" => zip_zstd = true,
            "--encrypt-header" => encrypt_header = true,
            "--split-mb" => {
                let value: u64 =
                    parse_number(&take_value(args, &mut index, "--split-mb")?, "--split-mb")?;
                if !(1..=1024 * 1024).contains(&value) {
                    return Err(CliError::Usage(
                        "--split-mb는 1~1048576 사이여야 합니다.".into(),
                    ));
                }
                split_mb = Some(value);
            }
            "--json" => json = true,
            "--help" | "-h" => {
                usage();
                return Ok(0);
            }
            value if value.starts_with('-') => {
                return Err(CliError::Usage(format!("알 수 없는 옵션입니다: {value}")))
            }
            value => positional.push(value.to_owned()),
        }
        index += 1;
    }
    if positional.len() < 2 {
        return Err(CliError::Usage(
            "출력 파일과 하나 이상의 입력 파일/폴더를 지정하세요.".into(),
        ));
    }
    let output = PathBuf::from(&positional[0]);
    let format = format.unwrap_or_else(|| output_format(&positional[0]));
    let sources: Vec<PathBuf> = positional[1..].iter().map(PathBuf::from).collect();
    let password_value = password(password_value, password_stdin)?;
    let cancel = AtomicBool::new(false);
    let outcome = archive::create_as(
        &sources,
        &output,
        CreateOptions {
            level,
            format: &format,
            password: password_value.as_deref(),
            encrypt_header,
            zip_crypto,
            zip_zstd,
            split_size: split_mb.map(|mb| mb * 1024 * 1024),
        },
        &cancel,
        &|_| {},
    )?;
    if json {
        print_json(&outcome)?;
    } else {
        println!(
            "압축 완료: {} ({}개 파일, {}바이트, {}개 볼륨, {:.2}초)",
            outcome.path, outcome.files, outcome.bytes, outcome.parts, outcome.seconds
        );
    }
    Ok(0)
}

fn run(args: Vec<String>) -> Result<i32, CliError> {
    let Some(command) = args.first() else {
        usage();
        return Ok(2);
    };
    let rest = &args[1..];
    match command.as_str() {
        "help" | "--help" | "-h" => {
            usage();
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        "inspect" => command_inspect(rest),
        "verify" => command_verify(rest),
        "extract" => command_extract(rest),
        "create" => command_create(rest),
        other => Err(CliError::Usage(format!(
            "알 수 없는 명령입니다: {other} (help를 실행하세요)"
        ))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(args) {
        Ok(code) => code,
        Err(CliError::Usage(message)) => {
            eprintln!("사용법 오류: {message}");
            2
        }
        Err(CliError::Run(message)) => {
            eprintln!("오류: {message}");
            1
        }
    };
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::output_format;

    #[test]
    fn detects_output_format_by_extension() {
        assert_eq!(output_format("backup.tar.gz"), "tar.gz");
        assert_eq!(output_format("backup.TAR.ZST"), "tar.zst");
        assert_eq!(output_format("backup.tar.xz"), "tar.xz");
        assert_eq!(output_format("backup.tar.bz2"), "tar.bz2");
        assert_eq!(output_format("backup.7z"), "7z");
        assert_eq!(output_format("backup.zip"), "zip");
        assert_eq!(output_format("backup.unknown"), "zip");
    }
}
