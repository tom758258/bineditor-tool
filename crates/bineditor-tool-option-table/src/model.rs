use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Extra = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    OptionTable,
    ParseTemplate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub kind: Kind,
    pub format_version: u64,
    pub name: String,
    pub spaces: Vec<Space>,
    pub fields: Vec<Field>,
    pub features: Vec<Feature>,
    pub regions: Vec<Region>,
    pub batches: Vec<Batch>,
    pub evidence: Vec<Evidence>,
    pub reviews: Vec<Review>,
    pub baselines: Vec<Baseline>,
    pub removals: Vec<Removal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<Layout>,
}

impl Table {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            kind: Kind::OptionTable,
            format_version: 1,
            name: name.into(),
            spaces: vec![],
            fields: vec![],
            features: vec![],
            regions: vec![],
            batches: vec![],
            evidence: vec![],
            reviews: vec![],
            baselines: vec![],
            removals: vec![],
            layouts: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Space {
    pub id: String,
    pub unit: String,
    pub valid_bits: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Feature,
    Option,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub title: String,
    pub level: Level,
}

// Missing members are errors even when an explicit null is meaningful.
fn required<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(deserialize_with = "required")]
    pub width: Option<u16>,
    pub segments: Vec<Segment>,
    pub options: Vec<Choice>,
    pub extra: Extra,
    pub evidence: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub space: String,
    #[serde(deserialize_with = "required")]
    pub address: Option<String>,
    pub source_bits: Vec<u8>,
    #[serde(deserialize_with = "required")]
    pub target_bits: Option<Vec<u16>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub description: String,
    pub rule: Rule,
    pub extra: Extra,
    pub evidence: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Exact,
    Pattern,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub raw: String,
    pub kind: RuleKind,
    pub bits: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub id: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub id: String,
    pub region: String,
    pub sheet: String,
    pub range: String,
    pub selected_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceValue {
    Text(String),
    Number(String),
    Boolean(bool),
    Missing,
    Error(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cache {
    Literal,
    Cached,
    Missing,
    Error,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub text: String,
    pub strike: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub id: String,
    pub batch: String,
    pub cell: String,
    #[serde(deserialize_with = "required")]
    pub merge: Option<String>,
    pub display: String,
    pub stored: SourceValue,
    pub cache: Cache,
    #[serde(deserialize_with = "required")]
    pub fill: Option<String>,
    #[serde(deserialize_with = "required")]
    pub font: Option<String>,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Name,
    Description,
    Extra(String),
    Mapping,
    Rule,
    NewFeature,
    NewOption,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    SourceOnly,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Candidate {
    Feature(Feature),
    Option(Choice),
    Value(SourceValue),
    Mapping(Vec<Segment>),
    Rule(Rule),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub id: String,
    pub batch: String,
    pub evidence: Vec<String>,
    #[serde(deserialize_with = "required")]
    pub target: Option<String>,
    pub column: Column,
    pub status: Status,
    pub reason: String,
    #[serde(deserialize_with = "required")]
    pub candidate: Option<Candidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub segments: Vec<Segment>,
    #[serde(deserialize_with = "required")]
    pub rule: Option<Rule>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    pub batch: String,
    pub target: String,
    pub column: Column,
    pub value: SourceValue,
    pub key: Key,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub region: String,
    #[serde(deserialize_with = "required")]
    pub parent: Option<String>,
    pub key: Key,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Endian {
    Le,
    Be,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub space: String,
    pub first: String,
    pub last: String,
    pub file_start: String,
    pub step: u64,
    pub stride: u64,
    pub bytes: u8,
    #[serde(deserialize_with = "required")]
    pub endian: Option<Endian>,
    pub lsb: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub kind: Kind,
    pub format_version: u64,
    pub name: String,
    pub columns: Vec<Assignment>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub role: Role,
    pub header: String,
    pub offset: u32,
    pub radix: Radix,
    pub source: Source,
    pub blank: Blank,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Address,
    Bit,
    Name,
    Value,
    Option,
    Description,
    Custom(Custom),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Custom {
    pub title: String,
    pub level: Level,
    pub selected: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Radix {
    Auto,
    Binary,
    Decimal,
    Hex,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Display,
    Stored,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blank {
    Empty,
    CarryWithinBlock,
}
