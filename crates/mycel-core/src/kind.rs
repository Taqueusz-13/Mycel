use serde::{Deserialize, Serialize};

/// The shape of the data a batch carries. Kinds are a convention on top of Arrow columns:
///
/// * `Table`: any columns.
/// * `Stream`: rows with a `t` column (seconds since the run started).
/// * `Grid`: one `value` f32 column, width × height cells row by row, shape on the batch.
/// * `List`: an `index` and a `value` column, a sampled view of a large array.
/// * `Network`: edges with `src`, `dst` and optional `weight`.
///
/// A new kind is a new variant plus its layout convention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Table,
    Stream,
    Grid,
    List,
    Network,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Table, Kind::Stream, Kind::Grid, Kind::List, Kind::Network];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Table => "table",
            Kind::Stream => "stream",
            Kind::Grid => "grid",
            Kind::List => "list",
            Kind::Network => "network",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// A set of kinds a port accepts or produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindSet(pub u8);

impl KindSet {
    pub const ANY: KindSet = KindSet(0b1_1111);
    /// Kinds made of rows you can filter and group: tables, streams and lists.
    pub const ROWS: KindSet = KindSet::of(&[Kind::Table, Kind::Stream, Kind::List]);

    pub const fn of(kinds: &[Kind]) -> KindSet {
        let mut bits = 0u8;
        let mut i = 0;
        while i < kinds.len() {
            bits |= 1 << kinds[i] as u8;
            i += 1;
        }
        KindSet(bits)
    }

    pub fn contains(self, k: Kind) -> bool {
        self.0 & (1 << k as u8) != 0
    }

    pub fn intersects(self, other: KindSet) -> bool {
        self.0 & other.0 != 0
    }

    pub fn names(self) -> String {
        if self == KindSet::ANY {
            return "any".into();
        }
        Kind::ALL
            .into_iter()
            .filter(|k| self.contains(*k))
            .map(Kind::name)
            .collect::<Vec<_>>()
            .join("/")
    }
}
