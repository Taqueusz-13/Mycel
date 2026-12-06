#![allow(clippy::type_complexity)]
//! Files. v1 writes and reads Arrow IPC: snapshots out, chunked reading back in, so a file
//! bigger than RAM can stream through a graph a batch at a time.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arrow_array::RecordBatch;
use arrow_ipc::reader::FileReader;
use arrow_ipc::writer::FileWriter;
use arrow_schema::Schema;
use mycel_core::{Kind, Packet, SnapshotFn};

const KIND_KEY: &str = "mycel.kind";
const SHAPE_KEY: &str = "mycel.shape";

fn to_io<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

/// `~/.local/share/mycel`.
pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("mycel")
}

pub fn snapshot_root() -> PathBuf {
    data_dir().join("snapshots")
}

/// Writes record batches of one kind and shape to an Arrow IPC file.
pub struct IpcSink {
    writer: FileWriter<BufWriter<File>>,
    schema: Arc<Schema>,
    pub bytes: u64,
    pub rows: u64,
}

impl IpcSink {
    pub fn create(path: &Path, kind: Kind, shape: Option<[usize; 2]>, schema: &Schema) -> io::Result<IpcSink> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut meta: HashMap<String, String> = schema.metadata().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        meta.insert(KIND_KEY.into(), kind.name().into());
        if let Some([w, h]) = shape {
            meta.insert(SHAPE_KEY.into(), format!("{w}x{h}"));
        }
        let schema = Arc::new(Schema::new_with_metadata(schema.fields().clone(), meta));
        let writer = FileWriter::try_new(BufWriter::with_capacity(1 << 20, File::create(path)?), &schema).map_err(to_io)?;
        Ok(IpcSink { writer, schema, bytes: 0, rows: 0 })
    }

    pub fn write(&mut self, rb: &RecordBatch) -> io::Result<()> {
        let rb = RecordBatch::try_new(self.schema.clone(), rb.columns().to_vec()).map_err(to_io)?;
        self.bytes += rb.get_array_memory_size() as u64;
        self.rows += rb.num_rows() as u64;
        self.writer.write(&rb).map_err(to_io)
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.writer.finish().map_err(to_io)
    }
}

/// Write packets to `dir/<name>.arrow`. Packets whose schema, kind or shape changes start a
/// new part file (`<name>.1.arrow` and so on). Returns (files, rows).
pub fn write_packets(dir: &Path, name: &str, packets: &[Packet]) -> io::Result<(usize, u64)> {
    let mut files = 0;
    let mut rows = 0;
    let mut current: Option<(IpcSink, Kind, Option<[usize; 2]>, Arc<Schema>)> = None;
    for p in packets {
        let same = matches!(&current, Some((_, k, s, sc)) if *k == p.kind && *s == p.shape && sc.fields() == p.data.schema().fields());
        if !same {
            if let Some((sink, ..)) = current.take() {
                rows += sink.rows;
                sink.finish()?;
            }
            let file = if files == 0 { format!("{name}.arrow") } else { format!("{name}.{files}.arrow") };
            let sink = IpcSink::create(&dir.join(file), p.kind, p.shape, &p.data.schema())?;
            current = Some((sink, p.kind, p.shape, p.data.schema()));
            files += 1;
        }
        current.as_mut().unwrap().0.write(&p.data)?;
    }
    if let Some((sink, ..)) = current {
        rows += sink.rows;
        sink.finish()?;
    }
    Ok((files, rows))
}

/// Snapshot writer for the engine: one folder per snapshot, named by UTC time.
pub fn snapshot_fn() -> SnapshotFn {
    Arc::new(|parts: Vec<(String, Vec<Packet>)>| {
        let dir = snapshot_root().join(timestamp());
        let mut total = 0u64;
        for (name, packets) in &parts {
            let (_, rows) = write_packets(&dir, name, packets).map_err(|e| format!("snapshot failed: {e}"))?;
            total += rows;
        }
        Ok(format!("saved {} rows to {}", total, dir.display()))
    })
}

/// `2026-12-06_02-41-07` in UTC.
pub fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Reads an Arrow IPC file one batch at a time. Memory use is one batch, whatever the file size.
pub struct IpcChunks {
    reader: FileReader<BufReader<File>>,
    pub kind: Kind,
    pub shape: Option<[usize; 2]>,
}

impl IpcChunks {
    pub fn open(path: &Path) -> io::Result<IpcChunks> {
        let reader = FileReader::try_new(BufReader::with_capacity(1 << 20, File::open(path)?), None).map_err(to_io)?;
        let meta = reader.schema().metadata().clone();
        let kind = meta.get(KIND_KEY).and_then(|k| Kind::from_name(k)).unwrap_or(Kind::Table);
        let shape = meta.get(SHAPE_KEY).and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some([w.parse().ok()?, h.parse().ok()?])
        });
        Ok(IpcChunks { reader, kind, shape })
    }

    pub fn batches(&self) -> usize {
        self.reader.num_batches()
    }
}

impl Iterator for IpcChunks {
    type Item = io::Result<RecordBatch>;
    fn next(&mut self) -> Option<Self::Item> {
        self.reader.next().map(|r| r.map_err(to_io))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow_array::{ArrayRef, Float32Array};
    use mycel_core::{Batch, Budget};

    #[test]
    fn ipc_round_trip_keeps_kind_and_shape() {
        let budget = Budget::new(1 << 30, 0);
        let a: ArrayRef = Arc::new(Float32Array::from(vec![1.0f32; 12]));
        let rb = RecordBatch::try_from_iter([("value", a)]).unwrap();
        let p: Packet = Arc::new(Batch::forced(&budget, Kind::Grid, rb).shaped(4, 3));
        let dir = std::env::temp_dir().join(format!("mycel-io-test-{}", timestamp()));
        let (files, rows) = write_packets(&dir, "g", &[p.clone(), p]).unwrap();
        assert_eq!((files, rows), (1, 24));
        let chunks = IpcChunks::open(&dir.join("g.arrow")).unwrap();
        assert_eq!(chunks.kind, Kind::Grid);
        assert_eq!(chunks.shape, Some([4, 3]));
        let total: usize = chunks.map(|b| b.unwrap().num_rows()).sum();
        assert_eq!(total, 24);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn timestamp_looks_right() {
        let t = timestamp();
        assert_eq!(t.len(), 19);
        assert!(t.starts_with("20"));
    }
}
