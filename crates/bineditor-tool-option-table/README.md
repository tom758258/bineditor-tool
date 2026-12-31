# Option Table JSON

[繁體中文](README.zh-TW.md)

This internal Rust library works on UTF-8 byte slices and returns validated definitions or encoded bytes. It also supports safe file operations through Core. It has no spreadsheet, firmware or Desktop integration. Run `cargo test --locked -p bineditor-tool-option-table` from the workspace root.

| Kind | Suggested suffix | Draft 2020-12 | Synthetic examples |
| --- | --- | --- | --- |
| `option_table` | `.bopt.json` | [Table](schema/table.json) | [Routes](samples/routes.bopt.json), [missing reviews](samples/invalid-table.json) |
| `parse_template` | `.bopt-template.json` | [Template](schema/template.json) | [Stage](samples/stage.bopt-template.json), [unexpected sheet](samples/invalid-template.json) |

Both formats start at integer `format_version` 1 and evolve independently. The caller supplies the expected kind. Use `Codec::read` and `Codec::write` for interchange. Direct Serde conversion skips checks. Local schemas describe the structure. Rust additionally checks integer tokens, duplicate keys at any depth, references, consistency and resource limits. An unsupported positive version returns only the kind and version. A failed or cancelled call never supplies a partial result.

```rust
use bineditor_tool_option_table::{Codec, Document, Kind, Table};

let codec = Codec::default();
let draft = Document::Table(Box::new(Table::new("Stage")));
let bytes = codec.write(&draft, &|| false).unwrap();
let copy = codec.read(&bytes, Kind::OptionTable, &|| false).unwrap();
assert_eq!(draft, copy);
```

## Table rules

- Choose unique, stable IDs of 1–128 UTF-8 bytes across the document. Keep IDs through renaming and sorting. Names, row numbers and filenames do not identify records. Empty collections are required except `layouts`. A custom field belongs to features or options. Its ID indexes `extra`, where an absent key differs from empty text.
- Each space describes a logical unit and 1–32 valid bits. Addresses and file starts are canonical unsigned 64-bit hex strings such as `0x0` and `0x8CE7`. Pair source and destination bits by index, bit zero first in significance. A source bit belongs to one active mapping. Destination bits cover the feature width exactly once. Rules keep original text and fixed-width bits. Only patterns allow lowercase `x`. Active rules must be disjoint.
- A pending mapping review with evidence permits an unknown address, target order or width as explicit null. Check `Feature::mapping_complete` on validated data before interpreting a location. A feature with unknown width has no active options. Known-width rules can stand independently of an unresolved address. Text issues do not disable unrelated rules.
- Active choices live in `options`. Reviews refer to a specific column, batch and evidence in that batch. Proposed additions may only include custom fields selected in that batch, including fields on nested options. Current values can be entered manually. A new feature has no target yet. A pending review can represent uncertainty without inventing a value. `Table::resolve` returns a validated copy. Adopting a proposed addition carries its evidence forward. Source-only keeps the original evidence and drops the proposal. Edit existing fields and baselines explicitly on a draft and validate before replacing the current object.
- A baseline records one confirmed source per target and column via batch → region. The actual field retains the current value. Numeric source values keep their spelling as tagged strings. Missing values, empty text, unselected fields and absent baselines are distinct. Evidence holds display text, stored result, cache state, colors and optional text runs that must reconstruct the display. Removal keys retain the former mapping and optional rule with a surviving parent. Treat shared tables as sensitive because they can contain source text.
- Optional layouts describe one inclusive range per space. Step divides the address span. Stride covers 1–4 storage bytes. Multi-byte records require LE or BE. Valid bits must fit above the low-bit offset. A layout is a suggestion without a file binding.

## Templates and limits

Offsets count from zero at the first selected column, including hidden columns. Assign address, bit, name, value and option once each. Description is optional. Custom columns carry title, level and selection. Radix, display or stored source and blank handling belong to each assignment. Only addresses can carry within a block.

Default limits are 8 MiB of JSON, 250,000 values including containers, depth 32 counting the root, and 128 KiB per decoded string or key. These independent bounds limit input, many small allocations, recursion and large text. Wildcard checks have a separate budget of 33,554,432 bit comparisons charged by rule width to bound quadratic work. No value space is enumerated. These limits do not predict process memory. Supply a cancellation predicate for token scans, output and semantic checks.

## Saving and recovery

Use one `storage::Binding` per document and share Core's `safe_output::Session` across the workspace. Register all other open, incoming and protected paths in `Reservations`. Stop if any reservation fails. Hold these reservations through the operation. Assign each edit a unique revision and keep the snapshot immutable. Compare the current revision with `modified` after completion.

- Use `Binding::new` or `Binding::open`, then `prepare` and `run`. File reads use the default codec limits. `Destination::New` requires absence. `Current` requires the exact loaded version. `Replace` requires explicit approval of a compatible destination. For every template overwrite compare the previous and proposed columns and rules in the confirmation callback. Declining or dropping a request writes nothing.
- Cancel stale work with the request's cancellation handle. Once publication starts, wait for the result. Core stages and checks bytes in the destination directory. The library decodes and compares the temporary file and reopens the published path. An external writer can still act between the last check and native replacement.
- Use `Outcome.status` for saved state and `disk` for diagnostics. Only `Saved` and `SavedWithCleanupWarning` advance the saved revision. Inspect cleanup and retained paths even on failure. For `Unknown` or `WrittenPending`, keep the report and edits. Use read-only `recheck` or save under a fresh name. A matching read does not resolve directory sync errors or remove recovery records.
- Inspect only the requested target with `Session::inspect_bounded` and `storage::Candidate::inspect`. Only a complete, identified, validated output can be copied to an unused name. The original and journal stay in place. For a converted preview, `copy_preview` requires the source version from the same read and checks it again before publication. The production reader accepts version 1 only.
