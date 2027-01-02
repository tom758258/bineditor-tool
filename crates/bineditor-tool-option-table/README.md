# Option Table JSON

[繁體中文](README.zh-TW.md)

This internal Rust library works on UTF-8 byte slices and returns validated definitions or encoded bytes. It also supports safe file operations through Core. It extracts definitions from selected XLSX and ODS ranges locally. Desktop uses this library for the [standalone editor](../../docs/desktop/USER_GUIDE.md#option-table). Workbook extraction and template handling are library operations. Run `cargo test --locked -p bineditor-tool-option-table` from the workspace root.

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

## Manual edits

Use `edit::Edit::apply` on a disposable table copy. Only a validated table and its encoded bytes are returned on success. `RuleInput::preview` shows normalized bits before explicit pattern approval. Editing current values preserves source baselines. Removing a sourced item retains its original structural key where available. Desktop owns pending text, history and file selection. Offline review decisions use the same edit entry point; verified source ownership is separate from current manual content. The lookup module combines explicit source-to-destination bit pairs and matches confirmed rules without reading a binary file.

## Binary layout evaluation

Use `binary::Index::new` with shared immutable Table and explicitly confirmed layout snapshots (Arc) and a caller-provided index allocation allowance. It reports sparse physical byte/bit sources and complete storage units; `evaluate` accepts exact unit slices from the caller and combines them via the existing option lookup. Missing units remain unknown rather than zero. Check `location_ready` before using a feature location. Reverse lookup groups masks by stable feature ID, including distinct logical spaces. The index does not retain file contents or bind a file; the caller must discard outdated reads and confirm new layouts. `Edit::SetLayout` changes an optional suggested layout in a validated disposable copy, not the active binary. Desktop integration is separate.

## Templates and limits

Offsets count from zero at the first selected column, including hidden columns. Assign address, bit, name, value and option once each. Description is optional. Custom columns carry title, level and selection. Radix, display or stored source and blank handling belong to each assignment. Only addresses can carry within a block.

Default limits are 8 MiB of JSON, 250,000 values including containers, depth 32 counting the root, and 128 KiB per decoded string or key. These independent bounds limit input, many small allocations, recursion and large text. Wildcard checks have a separate budget of 33,554,432 bit comparisons charged by rule width to bound quadratic work. No value space is enumerated. These limits do not predict process memory. Supply a cancellation predicate for token scans, output and semantic checks.

## Saving and recovery

Use one `storage::Binding` per document and share Core's `safe_output::Session` across the workspace. Register all other open, incoming and protected paths in `Reservations`. Stop if any reservation fails. Hold these reservations through the operation. Assign each edit a unique revision and keep the snapshot immutable. Compare the current revision with `modified` after completion.

- Use `Binding::new` or `Binding::open`, then `prepare` and `run`. File reads use the default codec limits. `Destination::New` requires absence. `Current` requires the exact loaded version. `Replace` requires explicit approval of a compatible destination. For every template overwrite compare the previous and proposed columns and rules in the confirmation callback. Declining or dropping a request writes nothing.
- Cancel stale work with the request's cancellation handle. Once publication starts, wait for the result. Core stages and checks bytes in the destination directory. The library decodes and compares the temporary file and reopens the published path. An external writer can still act between the last check and native replacement.
- Use `Outcome.status` for saved state and `disk` for diagnostics. Only `Saved` and `SavedWithCleanupWarning` advance the saved revision. Inspect cleanup and retained paths even on failure. For `Unknown` or `WrittenPending`, keep the report and edits. Use read-only `recheck` or save under a fresh name. A matching read does not resolve directory sync errors or remove recovery records.
- Inspect only the requested target with `Session::inspect_bounded` and `storage::Candidate::inspect`. Only a complete, identified, validated output can be copied to an unused name. The original and journal stay in place. For a converted preview, `copy_preview` requires the source version from the same read and checks it again before publication. The production reader accepts version 1 only.

## Read a workbook range

Use `workbook::Workbook::open` with the workspace's shared output reservations. Keep the reservation while using the source. The library identifies the format by content and checks file identity and content again before delivery. Use `sheets()` in file order, including hidden sheets. For a sample or a full selection call `select(sheet_index, Rect::new(2, 1, 3, 9)?, cancel)`. Sheet indices start at zero. Rows and columns start at one and both endpoints are included (A2:I3). Pass a cancellation predicate that also rejects superseded requests. Check `version()` and call `verify` before reusing retained results. Reopen after a source change.

`cell` returns the underlying value, even in a covered position. `merged` gives the original rectangle and `anchor` its first cell, possibly outside the selection. A formula can have a stale cached value, an explicit empty string or no result (Blank). Numbers retain their spelling. ODS paragraphs and stored values are independent. XLSX display reconstruction covers exact zero padding and simple percentages. Unknown colors, unsupported formats and unresolved styles need review. The reader never evaluates formulas, fetches external content or writes to workbooks.

The reader accepts UTF-8 XML in classic single-disk ZIP with stored or Deflate entries, transitional XLSX worksheets and ODS tables. It excludes encrypted files, XLS and ZIP64. The grid is limited to 1,048,576 rows by 16,384 columns. Per call the defaults allow 16 MiB of source, 2,048 entries, 32 MiB inflated, 256 KiB per XML event, depth 64 (maximum 96), 128 KiB per text, 65,536 shared strings, 8,192 style records, 4,096 merges and 65,536 selected positions including anchors. The 144 MiB charge ceiling includes two source reads, ZIP indexing, decompressed parts, XML nodes and results. Reduce the budget to leave space for existing documents. This is an estimate, not an RSS guarantee. XML parts are bounded before parsing, events checked after tokenization. Repeated ODS blanks advance coordinates without expanding the grid.

Run `cargo test --locked -p bineditor-tool-option-table --test workbook` for synthetic comparisons, limits, cancellation and external changes.

## Extract and review a new Table

1. Use `extract::suggest` to look for headings in the first 64 rows and 192 columns of each sheet, including hidden sheets. A block reaching row 64 can extend to 512 data rows, adding up to 32,768 cells. Check the reported sample and truncation flag. Set an explicit `Area` to narrow a suggestion or choose a range outside the sample.
2. Call `extract::inspect` to see physical columns, examples, possible roles and gray cells. Duplicate or missing roles need manual mapping. For an explicitly chosen template, use `compare` and `review` to check moves, missing columns and sample conflicts. Offsets count hidden columns from zero. Only optional fields may be skipped. `Input::template` creates a separate template from a complete mapping.
3. Create an `Input` per confirmed area with its space, valid bits, column roles, radix, text source and selected custom fields. Bit indices are decimal. Select a radix for ambiguous numbers. Address carry is optional and stops at a block boundary. Use `continuations` for a confirmed owner and `pairings` for explicit destination bits. Combined Data can yield proposals without a template.
4. Create a fresh `Request` for each job and set the target draft revision. Call `extract::preview`. Check `formulas()` for cached results, `summary()` for unresolved mappings and `table()` for evidence and pending decisions. Use `revision` to inspect struck text edits. Rebuild the preview for corrections, range or mapping changes. Only selected custom columns enter the draft.
5. Inspect `conflicts` before adopting a proposed rule. `resolve` revalidates the choice and its baselines. Covered pairs, slash lists and wildcards wait for confirmation. Unknown addresses or bit order prevent location lookup. Unknown width also blocks dependent rules. Correct or explicitly exclude rows without an identifiable feature.
6. Pass the current request to `finish` and review the entire batch, including formulas. Cancellation must also cover superseded work. Delivery verifies the source and checks a full JSON round trip. The result is an unsaved Table. Use a separate `storage::Binding` for each document and keep source reservations during explicit saves.

Limits include 256 suggestions, 64 input areas, 512 columns and 1 MiB of headings per area, 64 slash pairs per cell and 8,192 reviews. The request allows a lower review limit and a smaller allocation budget than the 64 MiB estimate for extraction. Leave room for workbook reads, retained drafts and JSON verification. Shrink the selection on a limit error. The [integration tests](tests/workbook/extraction.rs) show complete calls.
