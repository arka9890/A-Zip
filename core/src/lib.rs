//! Lossless single-file compression core.
//!
//! Archive layout (all integers little-endian):
//!   magic        8 bytes  `RUSTCMP1`
//!   version      u32      currently 1
//!   level        i32      zstd level used
//!   source_size  u64      uncompressed size in bytes
//!   blake3       32 bytes hash of the uncompressed content
//!   name_len     u16      length of the original basename that follows
//!   name         name_len bytes (UTF-8 basename, informational only)
//!   payload               one zstd frame produced by a multithreaded encoder
//!
//! Compression hashes the input while streaming it into the encoder, then
//! seeks back and fills in the hash. Output is written to a temporary file in
//! the destination directory, synced, and atomically renamed into place, so
//! a failed run never leaves a partial archive at the destination.
//! Decompression re-hashes the output and only renames it into place when
//! size and hash both match the header.

use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Default zstd level: the speed/ratio sweet spot chosen for this app.
pub const DEFAULT_LEVEL: i32 = 3;

const MAGIC: &[u8; 8] = b"RUSTCMP1";
const VERSION: u32 = 1;
/// Folder archives carry a single zstd-compressed tar stream as payload.
const VERSION_DIR: u32 = 2;
const DIR_HASH_OFFSET: u64 = 8 + 4 + 4 + 2;
const DIR_FIXED_HEADER_LEN: usize = 18 + 32;
const HASH_OFFSET: u64 = 8 + 4 + 4 + 8;
const FIXED_HEADER_LEN: usize = 24 + 32 + 2;
const MAX_NAME_LEN: usize = 4096;
const BUFFER_LEN: usize = 256 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    InvalidInput(String),
    InvalidFormat(String),
    SizeMismatch { expected: u64, actual: u64 },
    HashMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::InvalidInput(m) => write!(f, "input tidak valid: {m}"),
            Error::InvalidFormat(m) => write!(f, "format arsip tidak valid: {m}"),
            Error::SizeMismatch { expected, actual } => {
                write!(f, "ukuran tidak cocok (header: {expected}, hasil: {actual})")
            }
            Error::HashMismatch => {
                write!(f, "hash BLAKE3 tidak cocok: arsip rusak atau korup")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Stats {
    pub input_size: u64,
    pub output_size: u64,
    pub elapsed: Duration,
    /// Input bytes/s when compressing, output bytes/s when decompressing.
    pub throughput_bytes_s: f64,
}

impl Stats {
    /// Percentage of the input saved by compression (negative if it grew).
    pub fn saved_percent(&self) -> f64 {
        if self.input_size == 0 {
            0.0
        } else {
            (1.0 - self.output_size as f64 / self.input_size as f64) * 100.0
        }
    }

    fn finish(input_size: u64, output_size: u64, start: Instant, processed: u64) -> Self {
        let elapsed = start.elapsed();
        let secs = elapsed.as_secs_f64();
        Stats {
            input_size,
            output_size,
            elapsed,
            throughput_bytes_s: if secs > 0.0 {
                processed as f64 / secs
            } else {
                0.0
            },
        }
    }
}

fn worker_count() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

fn temp_path_for(output: &Path) -> PathBuf {
    let mut tmp = output.to_path_buf();
    tmp.as_mut_os_string()
        .push(format!(".tmp-{}", std::process::id()));
    tmp
}

fn ensure_output_absent(output: &Path) -> Result<()> {
    if output.symlink_metadata().is_ok() {
        return Err(Error::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("file tujuan sudah ada: {}", output.display()),
        )));
    }
    Ok(())
}

/// Runs `inner` writing to a temp file next to `output`, then atomically
/// renames it into place. On any error the temp file is removed.
fn atomic_write<F, T>(output: &Path, inner: F) -> Result<T>
where
    F: FnOnce(&Path) -> Result<T>,
{
    ensure_output_absent(output)?;
    let tmp = temp_path_for(output);
    let _ = std::fs::remove_file(&tmp);
    match inner(&tmp) {
        Ok(output_size) => match std::fs::rename(&tmp, output) {
            Ok(()) => Ok(output_size),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(Error::Io(e))
            }
        },
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Compresses a single regular file to `output` (must not exist yet).
pub fn compress_file(input: &Path, output: &Path, level: i32) -> Result<Stats> {
    if !(1..=19).contains(&level) {
        return Err(Error::InvalidInput(format!(
            "level zstd harus 1..=19, diberikan {level}"
        )));
    }
    if input == output {
        return Err(Error::InvalidInput(
            "file sumber dan tujuan tidak boleh sama".to_string(),
        ));
    }
    let metadata = std::fs::metadata(input)?;
    if !metadata.is_file() {
        return Err(Error::InvalidInput(
            "input bukan file biasa (folder belum didukung di core ini)".to_string(),
        ));
    }
    let source_size = metadata.len();
    let name = input
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    if name.len() > u16::MAX as usize {
        return Err(Error::InvalidInput("nama file terlalu panjang".to_string()));
    }

    let start = Instant::now();
    let output_size = atomic_write(output, |tmp| {
        compress_inner(input, tmp, level, source_size, &name)
    })?;
    Ok(Stats::finish(source_size, output_size, start, source_size))
}

fn compress_inner(
    input: &Path,
    tmp: &Path,
    level: i32,
    source_size: u64,
    name: &str,
) -> Result<u64> {
    let mut out = File::create(tmp)?;

    // Placeholder header (zero hash); the real hash is seeked in at the end.
    out.write_all(MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&level.to_le_bytes())?;
    out.write_all(&source_size.to_le_bytes())?;
    out.write_all(&[0u8; 32])?;
    out.write_all(&(name.len() as u16).to_le_bytes())?;
    out.write_all(name.as_bytes())?;

    let mut reader = BufReader::with_capacity(BUFFER_LEN, File::open(input)?);
    let mut encoder = zstd::stream::Encoder::new(&mut out, level)?;
    encoder.set_pledged_src_size(Some(source_size))?;
    encoder.include_checksum(true)?;
    encoder.multithread(worker_count())?;

    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; BUFFER_LEN];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        encoder.write_all(&buf[..n])?;
    }

    let out = encoder.finish()?;
    out.seek(SeekFrom::Start(HASH_OFFSET))?;
    out.write_all(hasher.finalize().as_bytes())?;
    out.sync_all()?;
    Ok(out.metadata()?.len())
}

/// Decompresses an archive produced by [`compress_file`] to `output`
/// (must not exist yet). Fails if the content size or BLAKE3 hash of the
/// result does not match the archive header; no partial output is left.
pub fn decompress_file(input: &Path, output: &Path) -> Result<Stats> {
    if input == output {
        return Err(Error::InvalidInput(
            "file sumber dan tujuan tidak boleh sama".to_string(),
        ));
    }
    let archive_size = std::fs::metadata(input)?.len();

    let start = Instant::now();
    let output_size = atomic_write(output, |tmp| decompress_inner(input, tmp))?;
    Ok(Stats::finish(
        archive_size,
        output_size,
        start,
        output_size,
    ))
}

struct Header {
    source_size: u64,
    hash: [u8; 32],
    #[allow(dead_code)] // kept for callers/UIs that want the original name
    name: String,
}

fn read_header<R: Read>(reader: &mut R) -> Result<Header> {
    let mut fixed = [0u8; FIXED_HEADER_LEN];
    reader.read_exact(&mut fixed)?;
    if &fixed[0..8] != MAGIC {
        return Err(Error::InvalidFormat("magic tidak dikenal".to_string()));
    }
    let version = u32::from_le_bytes(fixed[8..12].try_into().unwrap());
    if version != VERSION {
        return Err(Error::InvalidFormat(format!(
            "versi arsip {version} tidak didukung"
        )));
    }
    let source_size = u64::from_le_bytes(fixed[16..24].try_into().unwrap());
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&fixed[24..56]);
    let name_len = u16::from_le_bytes(fixed[56..58].try_into().unwrap()) as usize;
    if name_len == 0 || name_len > MAX_NAME_LEN {
        return Err(Error::InvalidFormat(format!(
            "panjang nama tidak masuk akal: {name_len}"
        )));
    }
    let mut name_bytes = vec![0u8; name_len];
    reader.read_exact(&mut name_bytes)?;
    let name = String::from_utf8(name_bytes)
        .map_err(|_| Error::InvalidFormat("nama file bukan UTF-8".to_string()))?;
    if name.contains('/') || name.contains('\\') || name == ".." {
        return Err(Error::InvalidFormat(
            "nama file di header mengandung path".to_string(),
        ));
    }
    Ok(Header {
        source_size,
        hash,
        name,
    })
}

fn decompress_inner(input: &Path, tmp: &Path) -> Result<u64> {
    let file = File::open(input)?;
    let mut reader = BufReader::with_capacity(BUFFER_LEN, file);
    let header = read_header(&mut reader)?;

    let mut decoder = zstd::stream::Decoder::new(reader)?;
    let mut out = File::create(tmp)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; BUFFER_LEN];
    let mut total: u64 = 0;
    loop {
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        total += n as u64;
    }
    drop(decoder);

    if total != header.source_size {
        return Err(Error::SizeMismatch {
            expected: header.source_size,
            actual: total,
        });
    }
    if hasher.finalize().as_bytes() != &header.hash {
        return Err(Error::HashMismatch);
    }
    out.sync_all()?;
    Ok(total)
}

// ---------------------------------------------------------------------------
// Folder archives (format v2: one zstd-compressed tar stream, hashed whole).
// ---------------------------------------------------------------------------

struct HashWriter<W: Write> {
    inner: W,
    hasher: blake3::Hasher,
}

impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct HashReader<R: Read> {
    inner: R,
    hasher: blake3::Hasher,
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

fn validate_level(level: i32) -> Result<()> {
    if !(1..=19).contains(&level) {
        return Err(Error::InvalidInput(format!(
            "level zstd harus 1..=19, diberikan {level}"
        )));
    }
    Ok(())
}

fn cleanup_path(path: &Path) {
    if let Ok(md) = path.symlink_metadata() {
        if md.is_dir() {
            let _ = std::fs::remove_dir_all(path);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Compresses a single file or a whole folder tree to `output`.
pub fn compress_path(input: &Path, output: &Path, level: i32) -> Result<Stats> {
    let md = std::fs::metadata(input)?;
    if md.is_dir() {
        compress_dir(input, output, level)
    } else if md.is_file() {
        compress_file(input, output, level)
    } else {
        Err(Error::InvalidInput(
            "input bukan file biasa atau folder".to_string(),
        ))
    }
}

/// Decompresses any archive from [`compress_path`]: a `.rcz` file archive
/// extracts to a file, a folder archive extracts to a directory at `output`.
pub fn decompress_path(input: &Path, output: &Path) -> Result<Stats> {
    let mut f = File::open(input)?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[0..8] != MAGIC {
        return Err(Error::InvalidFormat("magic tidak dikenal".to_string()));
    }
    match u32::from_le_bytes(head[8..12].try_into().unwrap()) {
        VERSION => decompress_file(input, output),
        VERSION_DIR => decompress_dir(input, output),
        v => Err(Error::InvalidFormat(format!(
            "versi arsip {v} tidak didukung"
        ))),
    }
}

/// Compresses a folder tree to `output` (must not exist yet). Symlinks and
/// non-regular files inside the tree are rejected rather than followed.
pub fn compress_dir(input: &Path, output: &Path, level: i32) -> Result<Stats> {
    validate_level(level)?;
    if input == output {
        return Err(Error::InvalidInput(
            "file sumber dan tujuan tidak boleh sama".to_string(),
        ));
    }
    let metadata = std::fs::metadata(input)?;
    if !metadata.is_dir() {
        return Err(Error::InvalidInput("input bukan folder".to_string()));
    }
    let name = input
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "folder".to_string());
    if name.len() > u16::MAX as usize {
        return Err(Error::InvalidInput("nama folder terlalu panjang".to_string()));
    }

    let start = Instant::now();
    let (output_size, total) =
        atomic_write(output, |tmp| compress_dir_inner(input, tmp, level, &name))?;
    Ok(Stats::finish(total, output_size, start, total))
}

fn compress_dir_inner(
    input: &Path,
    tmp: &Path,
    level: i32,
    name: &str,
) -> Result<(u64, u64)> {
    let mut out = File::create(tmp)?;
    out.write_all(MAGIC)?;
    out.write_all(&VERSION_DIR.to_le_bytes())?;
    out.write_all(&level.to_le_bytes())?;
    out.write_all(&(name.len() as u16).to_le_bytes())?;
    out.write_all(&[0u8; 32])?; // hash placeholder, seeked in at the end
    out.write_all(name.as_bytes())?;

    let mut encoder = zstd::stream::Encoder::new(&mut out, level)?;
    encoder.include_checksum(true)?;
    encoder.multithread(worker_count())?;

    let mut total: u64 = 0;
    let hash;
    {
        let hw = HashWriter {
            inner: &mut encoder,
            hasher: blake3::Hasher::new(),
        };
        let mut builder = tar::Builder::new(hw);
        append_dir_recursive(&mut builder, input, Path::new(""), &mut total)?;
        builder.finish()?;
        let hw = builder.into_inner()?;
        hash = *hw.hasher.finalize().as_bytes();
    }

    let out = encoder.finish()?;
    out.seek(SeekFrom::Start(DIR_HASH_OFFSET))?;
    out.write_all(&hash)?;
    out.sync_all()?;
    Ok((out.metadata()?.len(), total))
}

fn append_dir_recursive<W: Write>(
    builder: &mut tar::Builder<W>,
    host_dir: &Path,
    rel_dir: &Path,
    total: &mut u64,
) -> Result<()> {
    let mut entries = Vec::new();
    for e in std::fs::read_dir(host_dir)? {
        entries.push(e?);
    }
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let ft = entry.file_type()?;
        let host = entry.path();
        let rel = rel_dir.join(entry.file_name());
        if ft.is_symlink() {
            return Err(Error::InvalidInput(format!(
                "symlink tidak didukung: {}",
                host.display()
            )));
        } else if ft.is_dir() {
            builder.append_dir(&rel, &host)?;
            append_dir_recursive(builder, &host, &rel, total)?;
        } else if ft.is_file() {
            let md = entry.metadata()?;
            *total += md.len();
            let mut header = tar::Header::new_gnu();
            header.set_size(md.len());
            header.set_entry_type(tar::EntryType::Regular);
            if let Ok(mtime) = md.modified() {
                if let Ok(d) = mtime.duration_since(std::time::UNIX_EPOCH) {
                    header.set_mtime(d.as_secs());
                }
            }
            builder.append_data(&mut header, &rel, File::open(&host)?)?;
        } else {
            return Err(Error::InvalidInput(format!(
                "jenis file tidak didukung: {}",
                host.display()
            )));
        }
    }
    Ok(())
}

/// Decompresses a folder archive (format v2) to the directory `output`
/// (must not exist yet). Entries are extracted into a temporary directory
/// and only renamed into place after the whole-archive hash verifies.
pub fn decompress_dir(input: &Path, output: &Path) -> Result<Stats> {
    if input == output {
        return Err(Error::InvalidInput(
            "file sumber dan tujuan tidak boleh sama".to_string(),
        ));
    }
    let archive_size = std::fs::metadata(input)?.len();

    let start = Instant::now();
    ensure_output_absent(output)?;
    let tmp = temp_path_for(output);
    cleanup_path(&tmp);
    let extracted = (|| -> Result<u64> {
        std::fs::create_dir(&tmp)?;
        let total = decompress_dir_inner(input, &tmp)?;
        std::fs::rename(&tmp, output)?;
        Ok(total)
    })();
    match extracted {
        Ok(total) => Ok(Stats::finish(archive_size, total, start, total)),
        Err(e) => {
            cleanup_path(&tmp);
            Err(e)
        }
    }
}

fn decompress_dir_inner(input: &Path, tmp: &Path) -> Result<u64> {
    let file = File::open(input)?;
    let mut reader = BufReader::with_capacity(BUFFER_LEN, file);
    let mut head = [0u8; DIR_FIXED_HEADER_LEN];
    reader.read_exact(&mut head)?;
    if &head[0..8] != MAGIC {
        return Err(Error::InvalidFormat("magic tidak dikenal".to_string()));
    }
    let version = u32::from_le_bytes(head[8..12].try_into().unwrap());
    if version != VERSION_DIR {
        return Err(Error::InvalidFormat(format!(
            "bukan arsip folder v2 (versi {version})"
        )));
    }
    let name_len = u16::from_le_bytes(head[16..18].try_into().unwrap()) as usize;
    if name_len == 0 || name_len > MAX_NAME_LEN {
        return Err(Error::InvalidFormat(format!(
            "panjang nama tidak masuk akal: {name_len}"
        )));
    }
    let mut expected_hash = [0u8; 32];
    expected_hash.copy_from_slice(&head[18..50]);
    let mut name_bytes = vec![0u8; name_len];
    reader.read_exact(&mut name_bytes)?;
    let name = String::from_utf8(name_bytes)
        .map_err(|_| Error::InvalidFormat("nama folder bukan UTF-8".to_string()))?;
    if name.contains('/') || name.contains('\\') || name == ".." {
        return Err(Error::InvalidFormat(
            "nama folder di header mengandung path".to_string(),
        ));
    }

    let decoder = zstd::stream::Decoder::new(reader)?;
    let hash_reader = HashReader {
        inner: decoder,
        hasher: blake3::Hasher::new(),
    };
    let mut archive = tar::Archive::new(hash_reader);
    let mut total: u64 = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        if rel.as_os_str().is_empty() {
            return Err(Error::InvalidFormat("entri tar kosong".to_string()));
        }
        for c in rel.components() {
            match c {
                std::path::Component::Normal(_) | std::path::Component::CurDir => {}
                _ => {
                    return Err(Error::InvalidFormat(format!(
                        "path entri tidak aman: {}",
                        rel.display()
                    )))
                }
            }
        }
        let dest = tmp.join(&rel);
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                std::fs::create_dir_all(&dest)?;
            }
            tar::EntryType::Regular => {
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dest)?;
                total += io::copy(&mut entry, &mut f)?;
            }
            other => {
                return Err(Error::InvalidFormat(format!(
                    "jenis entri tar tidak didukung: {other:?}"
                )))
            }
        }
    }
    // Drain whatever the tar reader did not consume so the hash below
    // covers every payload byte the encoder produced.
    let mut tail = archive.into_inner();
    let mut buf = vec![0u8; BUFFER_LEN];
    loop {
        if tail.read(&mut buf)? == 0 {
            break;
        }
    }
    if tail.hasher.finalize().as_bytes() != &expected_hash {
        return Err(Error::HashMismatch);
    }
    Ok(total)
}

// ---------------------------------------------------------------------------
// UniFFI bridge for Android (feature `uniffi`). The desktop and CLI builds
// do not enable this feature, so they pay nothing for it.
// ---------------------------------------------------------------------------

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

#[cfg(feature = "uniffi")]
#[derive(uniffi::Record)]
pub struct FfiStats {
    pub input_size: u64,
    pub output_size: u64,
    pub elapsed_ms: u64,
    pub throughput_mib_s: f64,
}

#[cfg(feature = "uniffi")]
#[derive(Debug, uniffi::Error)]
pub enum FfiError {
    /// Core compression error, already rendered as a human-readable string.
    /// Named `text`, not `message`, which would clash with
    /// `Throwable.message` in the generated Kotlin bindings.
    Message { text: String },
}

#[cfg(feature = "uniffi")]
impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FfiError::Message { text } => write!(f, "{text}"),
        }
    }
}

#[cfg(feature = "uniffi")]
impl std::error::Error for FfiError {}

#[cfg(feature = "uniffi")]
impl From<Error> for FfiError {
    fn from(e: Error) -> Self {
        FfiError::Message {
            text: e.to_string(),
        }
    }
}

#[cfg(feature = "uniffi")]
impl From<&Stats> for FfiStats {
    fn from(s: &Stats) -> Self {
        FfiStats {
            input_size: s.input_size,
            output_size: s.output_size,
            elapsed_ms: s.elapsed.as_millis().min(u64::MAX as u128) as u64,
            throughput_mib_s: s.throughput_bytes_s / (1024.0 * 1024.0),
        }
    }
}

#[cfg(feature = "uniffi")]
#[uniffi::export]
pub fn ffi_compress(
    input: String,
    output: String,
    level: i32,
) -> std::result::Result<FfiStats, FfiError> {
    let stats = compress_path(Path::new(&input), Path::new(&output), level)?;
    Ok((&stats).into())
}

#[cfg(feature = "uniffi")]
#[uniffi::export]
pub fn ffi_decompress(
    input: String,
    output: String,
) -> std::result::Result<FfiStats, FfiError> {
    let stats = decompress_path(Path::new(&input), Path::new(&output))?;
    Ok((&stats).into())
}
