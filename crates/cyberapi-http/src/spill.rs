//! Desktop-only streaming of large HTTP response bodies (> `RESPONSE_LIMIT`) to disk.

use crate::SendError;
use bytes::Bytes;
use futures::{SinkExt as _, StreamExt as _};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, BufWriter, Cursor, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Default safety cap (4 GiB) when spilling desktop HTTP responses to disk.
pub(crate) const DESKTOP_SPILL_MAX: u64 = 4 * 1024 * 1024 * 1024;
/// Largest zstd window per RFC 9659.
const ZSTD_WINDOW: u64 = 8 * 1024 * 1024;
/// Chunk size used while streaming decompression on blocking threads.
const STREAM_CHUNK: usize = 64 * 1024;

static NEXT_SPILL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub(crate) struct SpillConfig {
    pub(crate) dir: PathBuf,
    pub(crate) max_bytes: u64,
}

impl SpillConfig {
    fn next_path(&self) -> PathBuf {
        let seq = NEXT_SPILL.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("resp-{}-{seq}.bin", std::process::id()))
    }
}

/// Response bytes either kept in RAM (<= limit) or spilled to a temporary file.
#[derive(Debug)]
pub(crate) enum RawBody {
    Memory(Vec<u8>),
    File { path: PathBuf, size: u64 },
}

impl RawBody {
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::File { size, .. } => *size,
        }
    }

    pub(crate) fn into_parts(self) -> (Vec<u8>, Option<PathBuf>, Option<u64>) {
        match self {
            Self::Memory(bytes) => (bytes, None, None),
            Self::File { path, size } => (Vec::new(), Some(path), Some(size)),
        }
    }
}

/// Removes leftover temporary spill files from previous desktop sessions.
pub fn clean_stale_spills(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_spill = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("resp-") && name.ends_with(".bin"));
        if is_spill {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn create_spill_file(dir: &Path, path: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    OpenOptions::new().write(true).create_new(true).open(path)
}

enum Chunk {
    Data(Bytes),
    Done,
}

fn run_writer(dir: PathBuf, path: PathBuf, mut rx: futures::channel::mpsc::Receiver<Chunk>) -> Result<u64, SendError> {
    let io_err = |err: std::io::Error| SendError::Http {
        message: format!("failed to write streamed response: {err}"),
    };
    let file = match create_spill_file(&dir, &path) {
        Ok(file) => file,
        Err(err) => return Err(io_err(err)),
    };
    let mut writer = BufWriter::with_capacity(STREAM_CHUNK, file);
    let mut written: u64 = 0;
    let mut finished = false;
    while let Some(chunk) = futures::executor::block_on(rx.next()) {
        match chunk {
            Chunk::Data(bytes) => {
                if let Err(err) = writer.write_all(&bytes) {
                    drop(writer);
                    let _ = std::fs::remove_file(&path);
                    return Err(io_err(err));
                }
                written = written.saturating_add(bytes.len() as u64);
            }
            Chunk::Done => {
                finished = true;
                break;
            }
        }
    }
    if !finished {
        drop(writer);
        let _ = std::fs::remove_file(&path);
        return Err(SendError::Http {
            message: "streamed response cancelled".into(),
        });
    }
    if let Err(err) = writer.flush() {
        drop(writer);
        let _ = std::fs::remove_file(&path);
        return Err(io_err(err));
    }
    Ok(written)
}

struct ActiveSpill {
    path: PathBuf,
    tx: Option<futures::channel::mpsc::Sender<Chunk>>,
    task: Option<tokio::task::JoinHandle<Result<u64, SendError>>>,
    queued: u64,
    max_bytes: u64,
}

impl ActiveSpill {
    async fn start(cfg: &SpillConfig, prefix: Vec<u8>) -> Result<Self, SendError> {
        let path = cfg.next_path();
        let dir = cfg.dir.clone();
        let task_path = path.clone();
        let (tx, rx) = futures::channel::mpsc::channel(8);
        let task = tokio::task::spawn_blocking(move || run_writer(dir, task_path, rx));
        let mut active = Self {
            path,
            tx: Some(tx),
            task: Some(task),
            queued: 0,
            max_bytes: cfg.max_bytes,
        };
        if !prefix.is_empty() && active.push(Bytes::from(prefix)).await? {
            let _ = active.finish().await;
            return Err(SendError::Http {
                message: "streamed response exceeded spill cap".into(),
            });
        }
        Ok(active)
    }

    async fn push(&mut self, data: Bytes) -> Result<bool, SendError> {
        let room = self.max_bytes.saturating_sub(self.queued);
        if room == 0 {
            return Ok(true);
        }
        let clipped = (data.len() as u64) > room;
        let chunk = if clipped { data.slice(..room as usize) } else { data };
        self.queued = self.queued.saturating_add(chunk.len() as u64);
        let Some(tx) = &mut self.tx else {
            return Err(self.finish_err().await);
        };
        if tx.send(Chunk::Data(chunk)).await.is_err() {
            return Err(self.finish_err().await);
        }
        Ok(clipped)
    }

    async fn finish_err(&mut self) -> SendError {
        self.tx.take();
        let Some(task) = self.task.take() else {
            return SendError::Http {
                message: "response writer closed early".into(),
            };
        };
        match task.await {
            Ok(Err(err)) => err,
            Ok(Ok(_)) => SendError::Http {
                message: "response writer closed early".into(),
            },
            Err(err) => SendError::Http {
                message: err.to_string(),
            },
        }
    }

    async fn finish(mut self) -> Result<(PathBuf, u64), SendError> {
        if let Some(mut tx) = self.tx.take() {
            let _ = tx.send(Chunk::Done).await;
        }
        let task = self.task.take().ok_or_else(|| SendError::Http {
            message: "response writer task missing".into(),
        })?;
        let size = task.await.map_err(|err| SendError::Http {
            message: err.to_string(),
        })??;
        Ok((self.path, size))
    }
}

/// Reads an HTTP response body into RAM up to `limit`, spilling to `spill` when exceeded.
pub(crate) async fn read_body_or_spill(
    mut body: Incoming,
    limit: usize,
    spill: Option<SpillConfig>,
) -> Result<(RawBody, bool, Vec<(String, String)>), SendError> {
    let http_err = |err: hyper::Error| SendError::Http {
        message: err.to_string(),
    };
    let hint = usize::try_from(hyper::body::Body::size_hint(&body).lower())
        .unwrap_or(0)
        .min(limit)
        .min(8 * 1024 * 1024);
    let mut raw = Vec::with_capacity(hint);
    let mut active: Option<ActiveSpill> = None;
    let mut trailers = Vec::new();
    let mut truncated = false;

    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(http_err)?;
        let data = match frame.into_data() {
            Ok(data) if data.is_empty() => continue,
            Ok(data) => data,
            Err(frame) => {
                if let Ok(fields) = frame.into_trailers() {
                    trailers.extend(super::native::pairs(&fields));
                }
                continue;
            }
        };
        if let Some(writer) = &mut active {
            if writer.push(data).await? {
                truncated = true;
                break;
            }
            continue;
        }
        let room = limit.saturating_sub(raw.len());
        if data.len() <= room {
            raw.extend_from_slice(&data);
            continue;
        }
        let Some(cfg) = &spill else {
            raw.extend_from_slice(&data[..room]);
            return Ok((RawBody::Memory(raw), true, trailers));
        };
        let mut writer = ActiveSpill::start(cfg, std::mem::take(&mut raw)).await?;
        let clipped = writer.push(data).await?;
        active = Some(writer);
        if clipped {
            truncated = true;
            break;
        }
    }

    match active {
        Some(writer) => {
            let (path, size) = writer.finish().await?;
            Ok((RawBody::File { path, size }, truncated, trailers))
        }
        None => Ok((RawBody::Memory(raw), false, trailers)),
    }
}

enum Sink {
    Memory {
        buf: Vec<u8>,
        limit: usize,
        spill: Option<SpillConfig>,
    },
    File {
        path: PathBuf,
        writer: BufWriter<File>,
        written: u64,
        max_bytes: u64,
    },
}

impl Sink {
    fn new(limit: usize, spill: Option<&SpillConfig>) -> Self {
        Self::Memory {
            buf: Vec::new(),
            limit,
            spill: spill.cloned(),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Memory { buf, .. } => buf.is_empty(),
            Self::File { written, .. } => *written == 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) -> std::io::Result<bool> {
        match self {
            Self::Memory { buf, limit, spill } => {
                let room = limit.saturating_sub(buf.len());
                if bytes.len() <= room {
                    buf.extend_from_slice(bytes);
                    return Ok(true);
                }
                let Some(cfg) = spill.clone() else {
                    buf.extend_from_slice(&bytes[..room]);
                    return Ok(false);
                };
                let path = cfg.next_path();
                let file = create_spill_file(&cfg.dir, &path)?;
                let mut writer = BufWriter::with_capacity(STREAM_CHUNK, file);
                if let Err(err) = writer.write_all(buf) {
                    drop(writer);
                    let _ = std::fs::remove_file(&path);
                    return Err(err);
                }
                let written = buf.len() as u64;
                *self = Self::File {
                    path,
                    writer,
                    written,
                    max_bytes: cfg.max_bytes,
                };
                self.push(bytes)
            }
            Self::File {
                path,
                writer,
                written,
                max_bytes,
            } => {
                let room = max_bytes.saturating_sub(*written);
                let take = (bytes.len() as u64).min(room) as usize;
                if take > 0
                    && let Err(err) = writer.write_all(&bytes[..take])
                {
                    return Err(err);
                }
                *written = written.saturating_add(take as u64);
                let _ = path;
                Ok(take == bytes.len())
            }
        }
    }

    fn finish(self) -> std::io::Result<RawBody> {
        match self {
            Self::Memory { buf, .. } => Ok(RawBody::Memory(buf)),
            Self::File {
                path,
                mut writer,
                written,
                ..
            } => {
                if let Err(err) = writer.flush() {
                    drop(writer);
                    let _ = std::fs::remove_file(&path);
                    return Err(err);
                }
                Ok(RawBody::File { path, size: written })
            }
        }
    }

    fn cleanup(self) {
        if let Self::File { path, writer, .. } = self {
            drop(writer);
            let _ = std::fs::remove_file(path);
        }
    }
}

fn open_input<'a>(input: &'a RawBody) -> std::io::Result<Box<dyn Read + 'a>> {
    match input {
        RawBody::Memory(bytes) => Ok(Box::new(Cursor::new(bytes.as_slice()))),
        RawBody::File { path, .. } => Ok(Box::new(BufReader::with_capacity(STREAM_CHUNK, File::open(path)?))),
    }
}

fn pump(reader: &mut dyn Read, sink: &mut Sink) -> std::io::Result<bool> {
    let mut chunk = [0u8; STREAM_CHUNK];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            return Ok(false);
        }
        if !sink.push(&chunk[..read])? {
            return Ok(true);
        }
    }
}

fn decode_zstd<'a>(reader: Box<dyn Read + 'a>, sink: &mut Sink) -> std::io::Result<bool> {
    let mut reader = BufReader::with_capacity(STREAM_CHUNK, reader);
    loop {
        if reader.fill_buf()?.is_empty() {
            return Ok(false);
        }
        let mut frame = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut reader, ZSTD_WINDOW)
            .map_err(std::io::Error::other)?;
        if pump(&mut frame, sink)? {
            return Ok(true);
        }
    }
}

fn decode_coding(coding: &str, input: &RawBody, sink: &mut Sink) -> Option<std::io::Result<bool>> {
    let reader = match open_input(input) {
        Ok(reader) => reader,
        Err(err) => return Some(Err(err)),
    };
    let result = match coding {
        "gzip" | "x-gzip" => pump(&mut flate2::read::MultiGzDecoder::new(reader), sink),
        "deflate" => pump(&mut flate2::read::ZlibDecoder::new(reader), sink),
        "br" => pump(&mut brotli_decompressor::Decompressor::new(reader, 4096), sink),
        "zstd" => decode_zstd(reader, sink),
        _ => return None,
    };
    Some(result)
}

fn decode_layer(
    coding: &str,
    input: &RawBody,
    cut: bool,
    limit: usize,
    spill: Option<&SpillConfig>,
) -> Option<(RawBody, bool)> {
    let mut sink = Sink::new(limit, spill);
    let mut result = decode_coding(coding, input, &mut sink)?;
    if result.is_err() && coding == "deflate" {
        sink.cleanup();
        sink = Sink::new(limit, spill);
        result = open_input(input).and_then(|reader| pump(&mut flate2::read::DeflateDecoder::new(reader), &mut sink));
    }
    match result {
        Ok(hit_cap) => sink.finish().ok().map(|body| (body, cut || hit_cap)),
        Err(_) if cut && !sink.is_empty() => sink.finish().ok().map(|body| (body, true)),
        Err(_) => {
            sink.cleanup();
            None
        }
    }
}

/// Decompresses `raw` according to `encoding`, spilling decoded output if needed.
/// Deletes intermediate spill files once decoded; keeps `raw` intact on fallback.
pub(crate) fn decompress_or_spill(
    encoding: &str,
    raw: RawBody,
    cut: bool,
    limit: usize,
    spill: Option<&SpillConfig>,
) -> (RawBody, bool) {
    let codings: Vec<String> = encoding
        .split(',')
        .map(|coding| coding.trim().to_ascii_lowercase())
        .filter(|coding| !["", "identity", "none"].contains(&coding.as_str()))
        .collect();
    if codings.is_empty() {
        return (raw, cut);
    }
    let mut owned: Option<RawBody> = None;
    let mut current_cut = cut;
    let mut intermediate: Vec<PathBuf> = Vec::new();
    for coding in codings.iter().rev() {
        let input = owned.as_ref().unwrap_or(&raw);
        let Some((next, next_cut)) = decode_layer(coding, input, current_cut, limit, spill) else {
            if let Some(RawBody::File { path, .. }) = owned {
                let _ = std::fs::remove_file(path);
            }
            for path in intermediate {
                let _ = std::fs::remove_file(path);
            }
            return (raw, cut);
        };
        if let Some(RawBody::File { path, .. }) = owned.take() {
            intermediate.push(path);
        }
        owned = Some(next);
        current_cut = next_cut;
    }
    for path in intermediate {
        let _ = std::fs::remove_file(path);
    }
    if owned.is_some()
        && let RawBody::File { path, .. } = &raw
    {
        let _ = std::fs::remove_file(path);
    }
    (owned.unwrap_or(raw), current_cut)
}
