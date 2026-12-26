use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
Penggunaan:
  rust-compressor compress [--level 1-19] [--force] <file> [output.rcz]
  rust-compressor decompress [--force] <arsip.rcz> [output]

Default: level zstd 3, output kompres = <file>.rcz,
output decompress = nama asli dari ekstensi .rcz.
";

struct Args {
    level: i32,
    force: bool,
    positionals: Vec<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        level: rust_compressor::DEFAULT_LEVEL,
        force: false,
        positionals: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--force" || a == "-f" {
            out.force = true;
        } else if a == "--level" {
            i += 1;
            let v = args
                .get(i)
                .ok_or_else(|| "--level membutuhkan nilai".to_string())?;
            out.level = v
                .parse()
                .map_err(|_| format!("level tidak valid: {v}"))?;
        } else if let Some(v) = a.strip_prefix("--level=") {
            out.level = v
                .parse()
                .map_err(|_| format!("level tidak valid: {v}"))?;
        } else if a.starts_with('-') {
            return Err(format!("opsi tidak dikenal: {a}"));
        } else {
            out.positionals.push(PathBuf::from(a));
        }
        i += 1;
    }
    Ok(out)
}

fn append_suffix(path: &PathBuf, suffix: &str) -> PathBuf {
    let mut p = path.clone();
    p.as_mut_os_string().push(suffix);
    p
}

fn default_decompress_output(input: &PathBuf) -> PathBuf {
    if input.extension().is_some_and(|e| e == "rcz") {
        input.with_extension("")
    } else {
        append_suffix(input, ".out")
    }
}

fn prepare_output(output: &PathBuf, force: bool) -> Result<(), String> {
    if output.symlink_metadata().is_ok() {
        if force {
            std::fs::remove_file(output)
                .map_err(|e| format!("gagal menimpa {}: {e}", output.display()))?;
        } else {
            return Err(format!(
                "file tujuan sudah ada: {} (pakai --force untuk menimpa)",
                output.display()
            ));
        }
    }
    Ok(())
}

fn report(verb: &str, input: &PathBuf, output: &PathBuf, s: &rust_compressor::Stats) {
    println!("{verb}: {} -> {}", input.display(), output.display());
    println!(
        "Ukuran {} -> {} byte  ({:+.1}%)",
        s.input_size,
        s.output_size,
        -s.saved_percent()
    );
    println!(
        "Waktu {:?}  ({:.1} MiB/s)",
        s.elapsed,
        s.throughput_bytes_s / (1024.0 * 1024.0)
    );
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = argv.first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    if command == "-h" || command == "--help" || command == "help" {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if command != "compress" && command != "decompress" {
        eprintln!("perintah tidak dikenal: {command}\n\n{USAGE}");
        return ExitCode::from(2);
    }

    let args = match parse_args(&argv[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if args.positionals.is_empty() || args.positionals.len() > 2 {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }
    let input = &args.positionals[0];
    let output = args.positionals.get(1).cloned().unwrap_or_else(|| {
        if command == "compress" {
            append_suffix(input, ".rcz")
        } else {
            default_decompress_output(input)
        }
    });

    if let Err(e) = prepare_output(&output, args.force) {
        eprintln!("Gagal: {e}");
        return ExitCode::FAILURE;
    }

    let result = if command == "compress" {
        rust_compressor::compress_path(input, &output, args.level)
    } else {
        rust_compressor::decompress_path(input, &output)
    };
    match result {
        Ok(stats) => {
            report(command, input, &output, &stats);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}
