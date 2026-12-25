# Agent Instructions

These instructions define long-term, repository-specific boundaries for agents working on `bineditor-tool`.
Keep changes small, preserve clear component ownership, and do not build future layers before a concrete requirement exists.

## 1. Project Context

- Read the affected code, relevant documentation and accepted requirements before changing behavior.
- BinEditor Tool is a desktop BIN and Intel HEX editor and read-only comparison tool for Windows and Linux. Protect user data, exact byte values and address semantics.
- At initialization the repository may contain only `.gitignore`, `.gitattributes` and this file. The layout and commands below apply as their components are created. Do not add placeholders, manifests, scripts or workflows merely to satisfy a check.

## 2. Repository And Architecture Boundaries

- Use one root Cargo workspace with `crates/bineditor-tool-core/` (library package `bineditor-tool-core`) and `apps/desktop/` (application package `bineditor-tool-desktop`). Track the root `Cargo.lock`. Share the workspace version and build output.
- Desktop depends directly on Core through a Rust path dependency. Core builds and tests without a window system, graphics context or Desktop dependencies. Keep egui, eframe, native dialogs, clipboard access and GUI state in Desktop.
- Core owns byte and address calculations, storage, parsing, conversion, editing, undo/redo, validation, search, comparison, checksums and safe file operations. Return structured results and errors that Desktop can localize.
- Desktop owns windows, tabs, focus, selections, rendering, action routing, task coordination, confirmations, preferences, bookmarks, recent paths and offline Help. Keep UI commands thin. Reuse Core decisions for previews and execution.
- Keep project maintenance programs in root `scripts/`. Build, verification, packaging and documentation tools may run during development. The distributed editor must run without the source tree, scripts or a Python installation.
- Keep the initial product to Core and Desktop. Desktop may manage background threads within its own process. Do not add another crate, CLI, separate worker process, IPC service, web frontend or plug-in system without a concrete requirement.

## 3. Binary Data And File Safety

- Keep byte addresses, lengths and displayed address units distinct. Use checked arithmetic and handle offsets beyond 32 bits. Display units are 1, 2 and 4 bytes. Byte sequences can have any supported length, including 3.
- Preserve explicit format choices, Intel HEX record validation, original addresses, sparse gaps and actual byte values. An undefined byte differs from an explicit `FF`. Never fall back to BIN after a requested Intel HEX parse fails.
- Apply the 256 MiB editing limit to BIN length or defined Intel HEX data. Use bounded reads for larger read-only inputs. Do not allocate a dense buffer for the entire sparse address span.
- Apply the same permission, bounds, capacity and destination checks to every entry point. Protect read-only and comparison sources, including against export to a source through a path alias. Comparison has no merge or edit path.
- Validate a complete operation before applying it. Overwrite must never silently extend the file. Reject invalid or unrepresentable edits as a whole. Preserve the difference between overwrite, insertion, range deletion and filling.
- Keep independent undo and redo stacks for each editable document. Undo and redo act on the active document. Across all documents and both stacks combined, limit history to 512 MiB and 200 operations. Count each committed bulk edit as one operation. If a single edit cannot fit, reject it before changing data or evicting history. Keep history in memory only. Never spill it to disk.
- Check for external changes and enforce overwrite confirmations. Stage output in the destination directory and use safe replacement. Never fall back to truncating the original. Failures and cancellations before replacement must leave the original intact. Preserve unsaved edits on failure or cancellation. Temporary files for safe output are separate from undo storage. Update the path and saved state only after confirmed success. Selection export leaves the source unchanged.

## 4. Desktop And Background Work

- Follow existing Desktop conventions for equivalent operations. Keep commands, menus, toolbar, shortcuts, context menus and Help aligned. Respect focused text input, IME composition, modal dialogs and the active comparison side.
- Render visible data and request bounded ranges. Keep long work off the UI thread. Associate results with their document, revision and operation. Reject stale results after edits, cancellation, tab changes or closure as applicable.
- Protect conflicting changes during a job. Handle errors, cancellation, cleanup and shutdown explicitly. For file output, allow cancellation only before final replacement begins. Once replacement starts, wait for completion, verify the actual state on disk and report the outcome, including any uncertainty. Never report a committed replacement as cancelled or a failed or partial operation as successful. Report cleanup errors alongside the primary error.
- Keep user preferences and session state separate from firmware. Avoid logging file contents, clipboard data, sensitive paths or other private information.

## 5. Repository Hygiene And Dependencies

- Prefer small synthetic inputs. Keep shared tracked fixtures under `tests/fixtures/`. Use `tests/fixtures/raw/` for exact-byte fixtures with custom or missing extensions. Keep large, private or real device files out of Git. Generate large boundary cases in temporary locations when needed.
- Keep local inputs and exports under `data/` or `Local/` and build results under `target/`, `dist/` or `artifacts/`. Review staged files explicitly. Ignore patterns cannot protect every custom filename or an already tracked file.
- Do not add a dependency until the implementation needs it. Prefer the standard library and established Rust crates. Keep platform-specific code narrow. Avoid speculative async runtimes, storage layers or abstractions.
- Keep packaging and distribution changes separate from editor behavior unless the task explicitly covers both.

## 6. Testing And Validation

- Identify the requested behavior, directly affected paths and meaningful failure cases before testing. Run the narrowest relevant checks first. Cover normal behavior, relevant boundaries, failures and cleanup in proportion to the risk. Check other affected entry points when they share the same cause.
- Test each contract primarily at its owning layer. Keep package integration tests in that package's `tests/`. Use Core tests for exact bytes, addresses, sparse gaps, history and file safety. Use Desktop tests for visible behavior, action routing and actual integration. Test scripts for the development workflow they own.
- Use disposable files for destructive and failure-path tests. When relevant, check byte-for-byte outcomes, preserved originals, cancellation, late results, incomplete writes and failed cleanup. Never run a destructive check against a user's original firmware.
- Prefer improving focused coverage over adding a permanent test for each minor fix. Avoid tests coupled to source-text fragments, private names, incidental execution order, pixel snapshots or non-contractual wording.
- For documentation-only changes, check the affected references, paths and commands. For Git rule changes, check staging and byte-preserving checkouts. Keep routine CI proportional. Do not add a job or expand a platform matrix merely for a local check.
- Once the corresponding package and lockfile exist, select applicable focused commands from the repository root.

```text
cargo test --locked -p bineditor-tool-core
cargo test --locked -p bineditor-tool-desktop
```

Use the applicable workspace baseline for shared changes and broad verification when practical.

```text
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

- Report the tested revision, platform, commands, relevant evidence and limitations. Distinguish PASS, FAIL, SKIPPED, BLOCKED and NOT RUN. Headless tests alone cannot establish native GUI, clipboard, DPI or OS behavior.
- Reserve formal release acceptance for release candidates or directly affected packaging work. Keep normal CI, manual builds and acceptance distinct. Verify the same candidate files that will be distributed. Do not rebuild an accepted candidate or publish based on ordinary CI alone.

## 7. Documentation Boundary

- Keep `README.md` and `README.zh-TW.md` as aligned project entry points once present. Maintain the English and Traditional Chinese Desktop guides together under `docs/desktop/USER_GUIDE.md` and `docs/desktop/USER_GUIDE.zh-TW.md`.
- Update affected user-facing Help and translations with behavior changes. Keep setup, architecture and maintainer details separate from operator instructions. If Help assets are generated, change their canonical sources and use the repository's actual generator.
- Keep tracked documentation durable. Exclude transient review notes, private scratch files, temporary validation output and run-specific evidence.

## 8. Scope Control And Change Discipline

- Prefer the smallest implementation that establishes the current requirement. Avoid unrelated refactoring, speculative dependencies and future phases.
- Preserve approved ownership, data semantics, persistence and distribution choices. Obtain confirmation before changing an established boundary outside the approved task.
- Before finishing, review the diff and directly affected behavior. Report what changed, what was verified, any known defects and what remains unverified.
