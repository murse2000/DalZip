use std::{path::PathBuf, sync::atomic::AtomicBool, time::Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 || args.len() > 7 {
        eprintln!(
            "사용법: compress_bench <zip|7z|tar.gz> <level 0|1|6|9> <원본 폴더> <출력 파일> [암호] [zipcrypto|header]"
        );
        std::process::exit(2);
    }
    let format = &args[1];
    let level: i64 = args[2].parse().expect("압축 수준");
    let source = PathBuf::from(&args[3]);
    let output = PathBuf::from(&args[4]);
    let password = args.get(5).map(String::as_str);
    let mode = args.get(6).map(String::as_str);
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    match dalzip_lib::archive::create_as(
        std::slice::from_ref(&source),
        &output,
        dalzip_lib::archive::CreateOptions {
            level,
            format,
            password,
            encrypt_header: mode == Some("header"),
            zip_crypto: mode == Some("zipcrypto"),
            zip_zstd: mode == Some("zstd"),
            split_size: None,
        },
        &cancel,
        &|_| {},
    ) {
        Ok(outcome) => {
            let wall = started.elapsed().as_secs_f64();
            println!(
                "{}\t{}\t{}\t{:.4}\t{:.4}",
                outcome.path, outcome.bytes, outcome.files, outcome.seconds, wall
            );
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
