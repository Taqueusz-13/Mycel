use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_select::concat::concat_batches;
use arrow_schema::{Field, Schema};
use mycel_core::{Batch, Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Ticket, outputs};
use mycel_io::IpcChunks;

use crate::basics;
use crate::util::*;

pub const KINDS: &[&str] = &["from file", "table", "stream", "grid", "list", "network"];

/// Streams an Arrow IPC file through the graph at a set rate, one batch in memory at a time.
/// When the cap is full it waits instead of dropping, so a file bigger than RAM passes through.
///
/// The batch being read is counted against the budget at its real size, including the part
/// still waiting to be sent, so the memory readout matches what the process holds.
pub struct FileSource {
    p: Params,
    reader: Option<IpcChunks>,
    pending: Option<(RecordBatch, Ticket)>,
    opened: String,
    acc: Accum,
    rows: u64,
    last_bytes: u64,
    finished: bool,
}

impl FileSource {
    pub fn new() -> FileSource {
        FileSource {
            p: Params::new(vec![
                ParamSpec::text("path", "Arrow file", ""),
                ParamSpec::float("rate", "rows / s", 1.0, 1e10, 1e7).log(),
                ParamSpec::boolean("loop", "loop", true),
                ParamSpec::choice("kind", "kind", KINDS, 0).help("Use the file's mycel.kind, or treat it as another kind"),
                ParamSpec::text("shape", "grid size", "").help("WxH, for grids without mycel.shape"),
                ParamSpec::text("rename", "rename columns", "").help("old=new pairs, comma separated, such as time=t,val=value"),
                ParamSpec::button("reopen", "reopen"),
            ]),
            reader: None,
            pending: None,
            opened: String::new(),
            acc: Accum::default(),
            rows: 0,
            last_bytes: 0,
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

    fn kind_and_shape(&self, reader: &IpcChunks) -> (Kind, Option<[usize; 2]>) {
        let kind = match self.p.c("kind") {
            0 => reader.kind,
            i => Kind::from_name(KINDS[i]).unwrap_or(reader.kind),
        };
        let shape = parse_shape(self.p.t("shape")).or(reader.shape);
        (kind, shape)
    }
}

pub fn parse_shape(s: &str) -> Option<[usize; 2]> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
}

/// Parse "old=new, a=b" into pairs, skipping anything malformed.
pub fn parse_renames(s: &str) -> Vec<(String, String)> {
    s.split(',')
        .filter_map(|pair| {
            let (a, b) = pair.split_once('=')?;
            let (a, b) = (a.trim(), b.trim());
            (!a.is_empty() && !b.is_empty()).then(|| (a.to_string(), b.to_string()))
        })
        .collect()
}

/// Rename columns without copying any data.
pub fn rename(rb: RecordBatch, renames: &[(String, String)]) -> Result<RecordBatch, NodeError> {
    if renames.is_empty() {
        return Ok(rb);
    }
    let schema = rb.schema();
    let fields: Vec<Field> = schema
        .fields()
        .iter()
        .map(|f| match renames.iter().find(|(a, _)| a == f.name()) {
            Some((_, b)) => f.as_ref().clone().with_name(b),
            None => f.as_ref().clone(),
        })
        .collect();
    let schema = Arc::new(Schema::new_with_metadata(fields, schema.metadata().clone()));
    Ok(RecordBatch::try_new(schema, rb.columns().to_vec())?)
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
        let renames = parse_renames(self.p.t("rename"));
        let Some(reader) = self.reader.as_ref() else { return Err(NodeError("file not open".into())) };
        let (kind, shape) = self.kind_and_shape(reader);
        if kind == Kind::Grid && shape.is_none() {
            return Err(NodeError("this grid has no size: set grid size as WxH".into()));
        }
        let mut want = self.acc.take(self.p.f("rate") * ctx.dt);
        let mut waiting = false;
        while want > 0 {
            if self.pending.is_none() {
                // Don't read another batch unless one like the last would fit.
                let room = ctx.budget.ram_cap().saturating_sub(ctx.budget.ram_used());
                if self.last_bytes > room {
                    waiting = true;
                    break;
                }
                let next = self.reader.as_mut().and_then(|r| r.next());
                match next {
                    Some(r) => {
                        let rb = rename(r?, &renames)?;
                        let bytes = rb.get_array_memory_size() as u64;
                        self.last_bytes = bytes;
                        // It's already in memory, so it's counted even if that crosses the cap.
                        let t = ctx.budget.try_reserve(bytes).unwrap_or_else(|| ctx.budget.force(bytes));
                        self.pending = Some((rb, t));
                    }
                    None if self.p.b("loop") => {
                        self.open(&path)?;
                        break;
                    }
                    None => {
                        self.finished = true;
                        break;
                    }
                }
            }
            let Some((rb, ticket)) = self.pending.take() else { break };
            if kind == Kind::Grid || rb.num_rows() <= want {
                // The whole batch goes, and its ticket goes with it.
                want = want.saturating_sub(rb.num_rows());
                self.rows += rb.num_rows() as u64;
                let mut b = Batch::with_ticket(ticket, kind, rb);
                if let Some([w, h]) = shape {
                    b = b.shaped(w, h);
                }
                out[0].push(Arc::new(b));
                if kind == Kind::Grid {
                    break;
                }
                continue;
            }
            // Copy just the rows we want, so the piece we send is counted at its own size. The
            // rest stays a slice of the batch, which its ticket keeps counting in full.
            let estimate = (rb.get_array_memory_size() as u128 * want as u128 / rb.num_rows().max(1) as u128) as u64 + 1024;
            let Some(head_ticket) = ctx.reserve(estimate) else {
                self.pending = Some((rb, ticket));
                waiting = true;
                break;
            };
            let head = concat_batches(&rb.schema(), [&rb.slice(0, want)])?;
            let rest = rb.slice(want, rb.num_rows() - want);
            self.rows += head.num_rows() as u64;
            out[0].push(Arc::new(Batch::with_ticket(head_ticket, kind, head)));
            self.pending = Some((rest, ticket));
            want = 0;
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

    fn held_bytes(&self) -> u64 {
        self.pending.as_ref().map_or(0, |(_, t)| t.bytes())
    }
}
