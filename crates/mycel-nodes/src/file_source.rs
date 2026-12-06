use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_select::concat::concat_batches;
use mycel_core::{Batch, Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use mycel_io::IpcChunks;

use crate::basics;
use crate::util::*;

/// Streams an Arrow IPC file through the graph at a set rate, one batch in memory at a time.
/// When the cap is full it waits instead of dropping, so a file bigger than RAM passes through.
pub struct FileSource {
    p: Params,
    reader: Option<IpcChunks>,
    pending: Option<RecordBatch>,
    opened: String,
    acc: Accum,
    rows: u64,
    finished: bool,
}

impl FileSource {
    pub fn new() -> FileSource {
        FileSource {
            p: Params::new(vec![
                ParamSpec::text("path", "Arrow file", ""),
                ParamSpec::float("rate", "rows / s", 1.0, 1e10, 1e7).log(),
                ParamSpec::boolean("loop", "loop", true),
                ParamSpec::button("reopen", "reopen"),
            ]),
            reader: None,
            pending: None,
            opened: String::new(),
            acc: Accum::default(),
            rows: 0,
            finished: false,
        }
    }

    fn open(&mut self, path: &str) -> Result<(), NodeError> {
        self.reader = None;
        self.pending = None;
        self.finished = false;
        self.opened = path.to_string();
        let p = PathBuf::from(shellexpand(path));
        self.reader = Some(IpcChunks::open(&p).map_err(|e| NodeError(format!("can't open {}: {e}", p.display())))?);
        Ok(())
    }
}

fn shellexpand(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => p.to_string(),
    }
}

impl Node for FileSource {
    basics!(&[], ANY_OUT);

    fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let path = self.p.t("path").trim().to_string();
        if path.is_empty() {
            ctx.status = Some("set a path to an .arrow file".into());
            return Ok(out);
        }
        if self.p.take_button("reopen") || path != self.opened {
            self.open(&path)?;
        }
        let Some(reader) = self.reader.as_mut() else { return Err(NodeError("file not open".into())) };
        let (kind, shape) = (reader.kind, reader.shape);
        let mut want = self.acc.take(self.p.f("rate") * ctx.dt);
        let mut waiting = false;
        while want > 0 {
            let rb = match self.pending.take() {
                Some(rb) => rb,
                None => match reader.next() {
                    Some(r) => r?,
                    None if self.p.b("loop") => {
                        self.open(&path)?;
                        break;
                    }
                    None => {
                        self.finished = true;
                        break;
                    }
                },
            };
            // Grids go whole; anything else is cut to the rows we still want, copied so the
            // piece we send is counted at its own size.
            let (send, rest) = if kind == Kind::Grid || rb.num_rows() <= want {
                (rb, None)
            } else {
                let head = concat_batches(&rb.schema(), [&rb.slice(0, want)])?;
                (head, Some(rb.slice(want, rb.num_rows() - want)))
            };
            let bytes = send.get_array_memory_size() as u64;
            let Some(ticket) = ctx.reserve(bytes) else {
                // No room: put it all back and try again next tick.
                self.pending = Some(match rest {
                    Some(r) => concat_batches(&send.schema(), [&send, &r])?,
                    None => send,
                });
                waiting = true;
                break;
            };
            want = want.saturating_sub(send.num_rows());
            self.rows += send.num_rows() as u64;
            let mut b = Batch::with_ticket(ticket, kind, send);
            if let Some([w, h]) = shape {
                b = b.shaped(w, h);
            }
            out[0].push(Arc::new(b));
            self.pending = rest;
            if kind == Kind::Grid {
                break;
            }
        }
        let read = human_count(self.rows as f64);
        ctx.status = Some(if waiting {
            format!("{read} rows read, waiting for memory")
        } else if self.finished {
            format!("finished: {read} rows")
        } else {
            format!("{read} rows read")
        });
        Ok(out)
    }
}
