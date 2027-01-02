# BinEditor Tool — Desktop user guide

[繁體中文](USER_GUIDE.zh-TW.md) · [Project](../../README.md)

<a id="quick-start"></a>
## Quick start

On Windows 10 or 11 x64, extract the entire ZIP and double-click BinEditor Tool.exe in its folder. Keep the license files. If an error dialog appears, follow its advice to check the extracted files, desktop or display driver.

About, licenses and contextual Help keep the covered view visible without accepting background input.

On Linux, verify checksums.txt, allow execution and open the downloaded AppImage. A graphical desktop is required. Without FUSE, use APPIMAGE_EXTRACT_AND_RUN=1 for temporary extraction.

Use a disposable sample for your first operation. Edits stay in memory until a confirmed save.

1. Open or create a document from File.
2. Select a byte in the HEX grid. Type two hexadecimal digits to edit.
3. Press Ctrl+Z to undo, or use File → Save As to keep the original file.

A check mark toggles an independent option. A solid square picks one option in a group. In a button row, the check marks the active mode. Hover over, focus or click **?** for a short example. Esc dismisses an open hint.

F1 opens Help for the active context. A foreground operation gets a summary; expand or return without losing valid input.

The Help menu opens the manual, shortcuts or About. The manual is a separate tab and never edits background data. Ctrl+F searches the current language; F3 / Shift+F3 cycles matches. About displays the product version, language preference and environment information.

<a id="open"></a>
## Open and switch files

1. Choose **File → Open**, press **Ctrl+O**, or use the toolbar or empty workspace.
2. Choose Auto, Binary or Intel HEX and whether to request read-only access.
3. Select a file with the native picker.

| Format choice | Result |
| --- | --- |
| Auto | Recognizes `.bin` and `.hex` without regard to case. Other extensions (or none) ask for a format. |
| Binary or Intel HEX | Uses the selected format. Invalid Intel HEX is rejected rather than opened as BIN. |

If no
file is returned by the native picker, retry; service failure may be
indistinguishable from cancellation on some backends.

### Switch and close tabs

Every successful open creates a tab, except when the original source snapshot
can be confirmed (including aliases), which returns to the existing tab with
its original format, permission and selection. If source metadata changes or
identity cannot be confirmed, return to that tab and check again. Hover on a tab for its path, format and access.
Ctrl+Tab / Ctrl+Shift+Tab cycles tabs. Ctrl+W closes the active tab; a tab's
X, middle click or context menu closes that tab. File → Close all returns to
the empty workspace. Restarting does not restore documents.

<a id="recent"></a>
## Recent files and drag-and-drop

**File → Recent files** and the empty workspace show the same ten most recent successfully opened paths, newest first. Restarting does not reopen documents. Reopening an entry uses its last successful explicit format and requested read-only choice. Capacity is evaluated again. If a remembered format cannot parse the file, choose whether to select another format or return. Other errors retain the list and the current document.

### Manage the recent list

**View → Settings → File defaults → Record recent files** is enabled initially. Turning it off retains and pauses updates to the list; re-enabling does not backfill. Manage recent files removes individual items immediately or clears the whole list after confirmation. Full paths live in the active `state.json`; clear is not secure erasure of backups or previous picker directories. Recovering from a backup restores window state with an empty recent list. If automatic recording cannot save because the state file has changed on disk, a one-time status message appears; the opened document is unaffected. If removing an entry or clearing the list cannot be saved, a warning explains that old entries may reappear on restart.

### Open by dragging a file

Drop one file onto the main window to open it without changing the current edits or comparison. `.bin` and `.hex` (case-insensitive) open automatically; other extensions or no extension ask for the format. Use the existing Open or Open read-only menu when an explicit format or access mode is needed. Directories and identifiable multiple-file drops are rejected. Windows and Linux X11 provide file drop events; native Wayland support is not established. If dropping is unavailable, use Open or Recent files. The original-file backup, when selected, is one `.bak` beside the original.

<a id="navigate"></a>
## Navigate and select

Ordinary and read-only documents display 16 or 32 absolute bytes per row (16 by default); comparison keeps 16 per side. The unit dropdown selects 1, 2 or 4
bytes per display address. The main column header is the group index and the
optional second tier shows byte indices. HEX and ASCII refer to the same
bytes. `—` means a sparse gap, `··` or blank is outside the file, and `…`
means the value is not available yet. An explicit `FF` remains `FF`.
Settings controls grid intervals (follow address unit or every byte). View switches grid lines, ASCII, hover, current-row highlight, columns,
subcolumns. Theme is in View → Settings → Appearance. Narrow windows place ASCII
below each HEX row. If height is still insufficient, ASCII remains alongside HEX. When columns do not fit, drag the horizontal scrollbar at the bottom of the grid or click its track. The left address remains visible. The bar disappears when all columns fit.

### Jump or select a range

<a id="op-jump"></a>

- Ctrl+G: jump. Choose HEX/DEC and display address or exact Byte address.
  Display addresses locate the first byte of the group; if it is outside the
  document, use Byte mode. A gap inside the document may be selected.

<a id="op-range"></a>

- Ctrl+Shift+G: select range. Choose end address (inclusive) or nonzero length in the
  selected unit. Display group ranges clip only existing edge groups.
  Switching a precise Byte selection to whole groups shows both ranges and
  requires confirmation if expanded.
- Left/Right moves one byte; Up/Down moves one displayed row. Home/End moves to
  the current row boundary, Ctrl+Home/End to the first/last byte, and Page
  Up/Down by visible rows. Holding Shift extends from the anchor. Ctrl+A
  selects the active document. Esc collapses a multiselection when focused
  on the grid; modal cancellation never changes the underlying selection.
- Click HEX or ASCII to set the cursor, Shift-click to extend, double-click
  to select the existing bytes of one display group. Drag extends in either
  direction and scrolls near an edge. Wheel scrolling moves the view only.
  Right-click inside a selection preserves it; outside, a valid byte is
  located first. Shift+F10 or the Menu key opens the grid context menu. Esc
  dismisses it. Tab/Shift+Tab moves
  focus between controls.

### Understand the status summary

The two logical summary lines show the inclusive displayed-address endpoints,
selected address count, selected Bytes and the file length, in hexadecimal and
decimal. HEX also shows the selected and whole-file defined Byte counts.
The second line shows address, group offset, actual Byte address and value at
the pointer (or cursor when the pointer leaves), file format, mode, and
modified/save state. Both lines remain visible without scrolling and may wrap
when the window is narrow.

![HEX, ASCII and gaps](help/hex-ascii.png)

The HEX and ASCII cells share one Byte. The second cell is real FF; the gap is shown as —.

<a id="editing"></a>
## Create BIN and edit BIN or Intel HEX in memory

BIN (length) and Intel HEX (defined bytes) support memory edits up to
256 MiB. Explicit format choices also apply to .otp/.fpga. Requested
read-only and capacity read-only allow browsing and copying.

### Create a new file

1. Choose **File → New**, the toolbar, the empty workspace or **Ctrl+N** to create a BIN.
2. Choose an exact size (1 Byte through 256 MiB) or an inclusive final display address and 1, 2 or 4 Bytes per address.
3. Enter the initial value (`20` by default). A pattern such as `FF 03` repeats to fill the requested length, including a partial last repetition.
4. Review the preview and confirm creation.

**Size example:** a final address of `0xFF` with 2 Bytes per address produces 512 Bytes. A size of 5 Bytes remains 5 Bytes even when displayed in groups of four.

Each
successful creation opens a separate unnamed tab with an unsaved indicator;
no path or disk file is created, and initial content has no modified-byte
underlines or Undo entry.

### Type one Byte

Each editable tab has its own Overwrite / Insert typing mode. Choose the target mode on the toolbar. Clicking the active mode keeps it selected. Insert and the Edit menu toggle modes. Click one HEX cell, then type two 0–9/A–F digits:
the first is a draft and the second commits one actual Byte. Overwrite
advances one Byte and stops after the last Byte until you reposition.
Insertion places the new Byte before the cursor, shifts the original
tail, and advances to the first shifted original Byte. Use Edit → Append at EOF to insert at the end, including into an empty
opened BIN.
Mode, display unit, and actual Byte addresses are independent. ASCII is
for viewing and selection, not direct character editing.

### Intel HEX: gaps and address shifts

Intel HEX uses absolute byte addresses: a dash is an undefined gap, not FF.
Typing or filling writes a real value; Undo restores the original gap.
Overwrite cannot extend bounds. Insertion shifts all later data toward
higher addresses; deletion shifts all later data toward lower addresses by the
selected span, including its gaps. **Warning:** this changes firmware addresses without rewriting pointers, jump targets or start records. Preview reports the defined
data count, moved segments and shift distance. An operation crossing byte
address FFFFFFFF or the defined-data limit is rejected in full.
The insertion-mode status warns of a one-byte shift of following addresses.
Batch previews distinguish the preparation width from actual data movement
and display a warning about unchanged pointers, jump targets and start records.
A shifted last-address overflow identifies the actual address that would exceed FFFFFFFF.
The fixed status area keeps the complete selection summary and cursor, format,
mode and save state visible above work messages. The summary uses the full
width and wraps on narrow windows; only long work messages scroll. Cancel,
Dismiss message, Retry read and Cancel queued request remain in the action row, without changing
the visible data grid.
After clearing, explicitly append at the prior first address; an original
EOF-only file appends from zero. Undo/Redo restore bounds, gaps and anchor.
HEX expansion/cropping remain unavailable; BIN size operations are unchanged.

### Edit bits

<a id="op-bits"></a>

Right-click a HEX or ASCII cell and choose **Edit bits…**. Shift+F10 targets the cursor. The absolute byte address selects one aligned group of 1, 2 or 4 bytes regardless of selection direction. Read-only documents, comparisons, gaps and partial groups cannot be edited. Keep each original bit or set it to 0 or 1. Bit 0 is the least significant bit.

With 2 bytes per address, byte `0x45` targets `0x44–0x45`. For `34 12` in Little Endian, set Bit 8 to 1 and Bit 2 to 0 for `0x1234 → 0x1330`. Big Endian shows `0x3412 → 0x3013` and labels the changes Bit 0 and Bit 10. The pending bytes stay `30 13`. The initial order comes from Data inspector. Changes here stay local.

**Reset** clears choices. Esc closes an open dropdown first, then cancels editing. **Apply** overwrites in memory even in Insert mode. Undo restores the group in one step. Save separately to write to disk.

### Write multiple Bytes, repeat or fill

<a id="op-sequence"></a>

With multiple Bytes selected, typing an initial HEX digit opens the sequence
entry without changing the data or selection. Enter in the data grid opens
the sequence entry. Start with one group. Groups and Total Bytes share DEC/HEX. The other field shows the conversion, or a dash for a partial group. Enter complete HEX Bytes (for example `3546f7` or
`35 46 F7`, with whitespace/newlines between complete Bytes). A blank,
half-Byte, invalid character or invalid length is not writable.
Use the sequence controls, Edit menu, toolbar repeat entry, Ctrl+R or the
editable grid context menu to prepare the operation. Review the preview before confirming; Cancel writes nothing:

- **Overwrite** writes the pattern's requested length, starting at the
  lower selection endpoint or cursor. A write extending beyond EOF is
  rejected as a whole; overwrite does not grow the file.
- **Insert** places the sequence before the lower selection endpoint or
  cursor, retaining the shifted original data and its selection. Explicit
  append instead targets the position after the last Byte. Growth beyond
  256 MiB is rejected.
- **Repeat** uses either an exact positive count of complete pattern
  repetitions or an exact positive total Byte count. For example, 200 groups
  of `35 46 F7` write 600 Bytes; 302 Bytes write 100 groups then `35 46`.
  If changing the count mode would alter a length, choose the new length
  explicitly. For example, 7 Bytes of `37 84` end in `37`. Choose 3 groups (6 Bytes), 4 groups (8 Bytes), or keep 7 Bytes.
- **Fill selection** uses overwrite only and repeats/truncates the pattern
  to exactly cover the existing selection, not the rest of the document.

Review the preview (mode, inclusive Byte range, written length, differences,
shifted bytes, old/new size, bounded before/after excerpts and any bytes outside a multiselection). Inserted bytes have no previous values; a no-change overwrite adds no history. Confirm any
additional write beyond a multiselection explicitly; it never authorizes
overwrite beyond EOF. Changing the input or target invalidates the old
confirmation. Cancel does not change data, selection or history.

Esc, Backspace, Ctrl+Z, movement, selection, mode or tab changes and focus
loss cancel a half-Byte draft. Text controls retain local text editing:
Ctrl+A/Z/Y, copy, cut, paste and deletion apply to text, not the file.

<a id="transfer"></a>
## Import a file or copy and paste HEX

Import and paste default to overwrite independently of the grid mode. Choose **File → Import file** (Ctrl+I) on an editable BIN or Intel HEX tab.
Select the external file and check its format. Auto recognizes only .bin and
.hex, ignoring case. For other extensions choose Binary or Intel HEX.
An invalid HEX file is rejected in full. Import uses the disk version even if
a tab has unsaved edits. Importing the current file, including through an
alias, requires separate confirmation. To use a tab's current edits, copy
from that tab instead.

### Copy HEX

Use **Edit → Copy HEX** (Ctrl+C) or the grid context menu. Copy includes
unsaved changes and reads from low to high address, even for reversed
selections. Read-only tabs can copy. The result looks like `00 35 46 F7`. A gap
or an oversized selection stops the operation before a clipboard write.
Closing another tab keeps the copy pending. Wait for **Copied HEX** before
switching to the destination tab.
Copying or cutting text in a field supersedes a pending grid copy. For a paged
BIN, the editor rereads the selected bytes before delivery. If they differ,
it leaves the clipboard unchanged and marks the source as changed. If the
system rejects a write, check the clipboard before retrying.

On Windows, the final check for import or paged BIN copy temporarily blocks
writes and replacement of the source. If another program already has it
open for writing, close that writer and preview the import again. For a
paged BIN, reopen the tab before copying again.

### Paste HEX

Choose **Edit → Paste HEX** (Ctrl+V) or use the grid context menu. Paste
accepts complete hexadecimal bytes in either case, joined or separated by
spaces, tabs or newlines. `aaBB` and `AA BB` are equivalent. `A A`, `0xAA`
and half bytes are rejected. Copy and paste each accept up to 4 MiB of
raw data (4,194,304 bytes). For larger inputs use file import.
If a copy or cut fails, a grid paste requested before the error appears
will not open a preview. Check the clipboard and paste again.

### Clipboard timing and errors

Clipboard access runs in the background. Keep a text field focused while
pasting into it. Wait for the new value and preview before applying. Pasting
clears prior confirmations. A click that interrupts the read cannot apply
the old value. Typing, moving the caret or changing the selection cancels
the pending paste, including when a long field scrolls during a drag.
If the caret and selection stay put, a slight mouse movement still lets the
paste finish when you release the button. If you change the selection,
type or cut and then press Paste, the new paste uses the updated field.
If the read fails, check the field before trying again.

In a text field, release the copy, cut or paste shortcut before using it
again. Two quick paste presses count separately. A paste immediately after
a copy or cut waits for the write to succeed. This also applies when copying
HEX from the grid into a field. If that copy fails or is cancelled, the
field keeps its value. With no text selected, copy
and cut leave the clipboard unchanged and you can still paste. If an
earlier write fails, the pending paste stops. Pressing Copy or Cut with
no selection does not clear that failure. Check the clipboard and paste again.
If the clipboard is busy and the editor cannot queue your action, check
the field and retry.
If a cut is queued behind another clipboard operation, the editor
rejects further copies or cuts and keeps your selection. Retry after the cut
finishes.

When closing, cancelling work drops queued copies. A system write already
in progress can finish. If a cut is pending, choose **Wait then close** or
**Return** so the removed text can reach the clipboard. The editor warns you
before exit about unseen clipboard, file selection and import errors, including
failures to start a preview or apply an edit. Messages hidden behind a
dialog or below the visible preview count as unseen. If you cancel exit, only
errors you haven't fully viewed or dismissed appear on the next attempt.
You can read a long message in sections by scrolling through all its lines.

During validation and decoding, progress counts input text
bytes including whitespace. The preview keeps the original clipboard sample.
Paste again to refresh it.

### Review the transfer preview

Import and paste default to overwrite regardless of typing mode. BIN and paste
start at the lower selection endpoint or cursor. Intel HEX starts at its lowest
defined address. To relocate, enter an absolute hexadecimal **Byte** address,
including zero. Display grouping does not scale this value. Relative distances
are preserved. Only data is imported. Pointers and start records stay unchanged.

- **Overwrite** must fit entirely inside the destination. For example, writing
  AA — — BB over 11 22 33 44 keeps AA 22 33 BB. Enable **Fill source gaps**
  for AA FF FF BB at the factory gap fill, or set another fill byte. An explicit FF always writes FF.
- **Insert** shifts the tail once by the full span. Gaps in the source are
  filled (the applied gap fill, FF at installation). **Append** targets the end. An empty BIN or EOF-only
  HEX starts at zero. A cleared HEX retains its previous first address.
- Review the source, destination, inclusive write range, actual writes, differences, fill, movement and history cost. Confirm writes outside a multibyte selection separately.
  Short pastes leave the remaining bytes alone. Long pastes are never clipped.
  Use Fill selection for repetition.

Cancel before commit to leave the document unchanged. If the source changes,
preview it again. Each changed transfer is one Undo/Redo step. Neither file is
written. Grid cut is unavailable. Discarding edits on close loses them.

<a id="resize"></a>
## Delete a range or resize a BIN

Select a real Byte or range, then press Delete while the grid is focused,
choose Edit → Delete range, or use the editable grid context menu. This only
opens a preview. The initial range uses exact Byte offsets, regardless of
display grouping or selection direction. Set the start and end address (inclusive) or
the start and positive length, in DEC or HEX. Deleting moves the remaining
tail forward; review the removed values, the new join or EOF, the shift,
retained prefix and history payload. Deleting beyond the original selection
requires a separate confirmation; deleting the entire document also requires
the clear-document checkbox. Cancel preserves the original selection and data.

### Resize a BIN

Choose Edit → Resize file, then Expand or Crop. Enter an exact target size
in Bytes or an inclusive final display address using the tab's 1/2/4-byte
unit. With four Bytes per address, final address 2 means 12 Bytes; final
address 0 means 4 Bytes, not zero. Direct size 5 remains 5 Bytes. Conversion
between representations does not round an incomplete display group; enter
an explicit target if exact conversion is impossible. Expand appends one
complete HEX Byte (default FF) as many times as needed up to 256 MiB;
Crop keeps the requested prefix. A direction mismatch is rejected, while an
unchanged valid size is a no-op and preserves Redo. Hidden fill input does
not affect Crop. Only exact size 0 or deleting the whole actual range can
clear a file; both require explicit confirmation.

### Check before confirming

The preview shows the actual old/new size, operation range, removed or added
values, moved data, and the history payload (the complete allocation charge
is checked at commit). Changing inputs or retrying requires fresh preview
and confirmation. Once a file is cleared, its tab remains available: expand,
append, or undo/redo to restore content. Commands requiring an existing Byte
are unavailable on an empty file. No source bytes are changed on disk.

<a id="find"></a>
## Find HEX

1. Press **Ctrl+F** or use **Search → Find HEX**, the toolbar or the grid context menu.
2. Enter complete HEX bytes such as `35 46 F7` or `3546f7`. Spaces, tabs and newlines can separate bytes.
3. **F3** searches forward and **Shift+F3** backward, starting at the cursor without wrapping.
4. Choose **Use current selection** to require a complete match inside that range. Choose **List all** and click a row to go to a match.

Search includes unsaved edits and works on read-only documents. Gaps never match
FF. Searching leaves data, history, files and the clipboard unchanged. Closing
the movable search window leaves a running search cancellable from the status bar.

### Limit results to a range

Set a range under **Edit → Select range** (Ctrl+Shift+G) or **Select all** (Ctrl+A).
In a fixed range, the first step starts at the lowest address or, backward,
the highest possible start. The cursor lands on the first byte. Purple dots
outline the match in HEX and ASCII. The next step moves one byte from the
match start, so `AA AA` matches at 0 and 1 in `AA AA AA`. Rows show the byte
address followed by the display address and group offset in parentheses.
Hide or show results and page through up to 128 rows at a time. Changing
display units leaves the fixed range intact.

### Continue a search or refresh results

Enter inserts a newline. Escape leaves composition or a menu before closing
the window. Each tab keeps its own query for this session. **Search → Go to**
(Ctrl+G) or a manual selection resets stepping. Scrolling alone keeps it.
To replace the fixed range, choose **Use current selection** again. An edit
clears the results and requires a fresh fixed range. Reopen a paged BIN if
its identity or metadata checks fail. Same-length changes with restored
timestamps may escape detection.
If a page in a paged BIN contradicts the known count or order of matches, the editor hides
the old data and results. Reload the file before searching again.

### While a search is running

When busy, return, wait to search, or cancel the current job first when allowed.
A new search can replace a waiting search on the same tab. While the worker
runs and finishes, you can scroll and switch tabs but cannot edit its source.
A waiting page request keeps its original destination. If you rebuild the list,
choose the page again. Manual navigation or scrolling prevents a pending match
from moving the cursor. “Cursor unchanged” means the address was found but the
editor kept your position. After switching back to the app, click Search again
to confirm a pending prompt. F3 still works after you close the search window.

<a id="replace"></a>
## Replace HEX

In an editable BIN or Intel HEX document, choose **Search → Replace HEX (Ctrl+H)**. Enter equally long complete HEX byte patterns.

### Replace one match

1. Locate the desired match.
2. Check the replacement bytes and choose **Replace current match**.

### Replace all matches

1. Choose the whole file or a fixed selection.
2. Preview all replacements and confirm once.

**Example:** from `AA AA AA`, replacing `AA AA` with `11 22` gives:

| Operation | Result |
| --- | --- |
| Replace all | `11 22 AA` |
| Replace the second match only | `AA 11 22` |

**Important:** holes are not bytes. Replacement always overwrites equal-length bytes, even in grid Insert mode. Later addresses do not move; Intel HEX address bounds, gaps and start records remain unchanged. Each successful batch is one memory-only undoable change. Read-only documents cannot replace.

### Refresh after a change

- Renew a fixed range after editing. Replacement text remains while the same document and replacement panel stay open, but old matches and previews cannot be reused.
- Moving the selection away and back still invalidates an unconfirmed preview; a boundary search cannot restore a revoked match.
- If you start Previous or Next while holding a replacement or preview confirmation button, finish the search and click again. The earlier gesture is not submitted.
- Collapse replacement, close search or switch documents to clear the replacement text.

<a id="compare"></a>
## Read-only comparison

Use **Compare → Choose comparison files (Ctrl+M)**, the Compare toolbar button,
or a document tab's context menu. Open two documents first (the chooser also
offers ordinary and read-only opening). Click two distinct tabs in order to prefill A and B. A right-clicked tab takes priority as A. Without a current pair, two documents pair automatically. With three or more, choose B. Different physical
documents can have identical content. Comparison uses each current in-memory
version, including unsaved edits. Each BIN base is an absolute hexadecimal Byte
address, default 0; Intel HEX uses its absolute addresses. Swapping the sides
also swaps their BIN bases. Invalid addresses and the same document are rejected.

### Choose a side and arrangement

The comparison tab is independent of the editing tabs. Choose left/right or
stacked layout, and select the active A or B side or click a cell. The views
scroll together in aligned Byte coordinates; display units remain 1, 2, or 4
Bytes. Undefined gaps and out-of-range cells are distinct from real FF values.
Red backgrounds and short underlines on both HEX and ASCII sides identify definite differences; pending reads are not data.
In a short comparison window, pane labels and controls use less space. If the
full HEX and ASCII rows would still not fit on both sides, horizontal
scrolling reaches ASCII alongside HEX without reducing the data font size. Drag the shared scrollbar at the bottom or click the track. Both sides scroll together; the active side and selection remain unchanged. The bar disappears when both sides fit.
The difference list moves beside the grids when there is not enough height
for both the list and the data rows; the saved bottom-panel height is retained
for larger windows. If both the data inspector and difference list are open
but cannot fit separately, they share one right panel. Use its **Inspector**
and **Differences** buttons to switch without closing either function.
The most recently opened item is shown first, or the last chosen item for
the same pair after resizing. If there is no previous choice, differences
are shown first. Both resume their normal positions when space permits.
Only dragging the inspector or bottom list separator changes its remembered
size. Tall menus can be scrolled to reach their remaining items.

### Navigate differences

The **Difference list** is collapsible, resizable, and contains at most 200
complete ranges per page, with inclusive end addresses and actual Byte lengths.
Flip the list without moving the cursor, or click a range to locate its start.
**F7** moves to the next difference and **Shift+F7** to the previous one,
without wrapping. The first forward command selects the first difference.
The independent **F3/Shift+F3** search continuation is not changed by difference
navigation.

### Search a comparison side

<a id="op-compare-search"></a>

**Ctrl+F** opens the comparison search window on the active side. Search all
Bytes or fix the scope to the actual selection before searching. Results are
displayed in aligned coordinates; list-all shows at most 128 matches per page.
Use **Ctrl+G** for Go to, **Ctrl+Shift+G** for a range, or **Ctrl+A** for the
active side's whole span. A difference can be outside the active side;
it does not switch sides or make that side's old selection current.
**Ctrl+C** copies the actual selected side, low to high, as spaced uppercase
HEX. Gaps, outside positions, and more than 4 MiB are rejected as a whole.

### Read-only limits

Direct Byte editing, paste, transfer, resizing, replace and undo/redo are
not available on the comparison tab. Text inputs still support normal text
operations. Return to editing or press Escape after closing any foreground
window to keep the comparison. Ctrl+W on the comparison closes only it.
Confirmed closure of either source closes its comparison; returning leaves
the source and comparison available. A changed source version or BIN base
requires a new comparison. A paged-file source shown as invalid must be
reloaded. Cancellation retains no partial result; use retry
when offered. Shared background work protects only its actual source(s), and
the single waiting position does not capture a stale source copy. No source
is modified on disk. Comparison does not allow editing, replacement or merging.

![Comparison A/B and differences](help/comparison.png)

B is the active side in this example; F7 or Shift+F7 locates the next or previous difference.

<a id="option-table"></a>
## Option Table editor

### Extract from a spreadsheet

Choose **Tools → Option Table… → Extract…**. Open an XLSX or ODS file without opening a BIN. Select a suggested region or manually adjust the sheet, header (0 means none), and inclusive row and column bounds. Inspect the region to verify physical coordinates, merged anchors, and displayed versus stored values. Use the column controls to assign roles, radix, optional custom fields and address carry. Gray background/text filters only change the visible preview. Confirm additional regions individually.

Use corrections and grouping for explicitly confirmed addresses, continuation rows, exclusions and segment pairing. Preview again after a mapping change; the old decisions are no longer accepted. Inspect pending evidence and formula caches (never recalculated); the preview identifies each worksheet, selected range and physical cell. Confirm the batch and finish to create a new unsaved table. Returning or cancelling preserves the previous table and binary file. Confirm discard explicitly if replacing an unsaved table.

Open a template only while extracting; check movement, missing or ambiguous fields before confirming a mapping. Optional fields can be skipped. If a template changes before confirmation is applied, reopen it; the current mapping is preserved. Use Save template As separately to preserve column rules; combined Data must be split before saving a template. Check previous and proposed templates before overwriting. The finished table can be saved, reopened and reviewed without the spreadsheet or template.

Choose **Tools → Option Table…** to define how bits represent named options. You can start without a BIN file. The window has its own edits, history and file. Move or resize it, or choose **Stacked** to put the feature list above the details.

### View options in a BIN

Open a BIN and choose **View → Option panel → Load Table…**, selecting a saved `.bopt.json`. Or in the editor, choose **View in current BIN** after completing any unfinished fields. The confirmation shows the target file and whether the definition is unsaved. Enter the first and last logical addresses, BIN first byte (hexadecimal), bytes per storage unit, byte order, and advanced spacing/alignment if necessary. Choose **Preview**, check the value and physical source, then **Apply for this session**. Cancel leaves both documents unchanged.

The shared right panel switches between Data inspector and Option. Expand **Current layout** to check the logical address range, BIN origin and byte order. Select a feature to inspect its current value, physical bytes, and the active option’s description and custom text. Unknown bits are shown as question marks; pending candidates are not active matches. Current in-memory BIN edits and Undo/Redo update the value; insertion, deletion and source changes require confirmation again. Switch tabs to view their own confirmed definitions. Unload removes the association, not the BIN or Table. The editor is retained when applying; reopen it to continue editing. After closing, **Open Table editor** reopens the verified saved definition when available. Discarded unsaved drafts are not restored. An updated saved definition does not replace the applied snapshot until you explicitly apply it again; a known failed BIN source is unavailable until its layout is confirmed again. **Suggested layouts…** in the editor remembers or removes a layout in the Table's own undo history; only Save writes those suggestions. Neither applying nor saving the Table changes the BIN or its selection. Layouts are for BIN only; no comparison or Intel HEX mapping is implied.

Single-click a feature, use Up/Down, or move keyboard focus to another feature with Tab/Shift+Tab to preview its physical sources. A feature removed by a filter or page change is no longer an action target. Teal marks are source hints, not selection or unsaved-edit indicators. Use **Locate**, double-click or press Enter in the list to jump to the exact contributing byte. Choose another physical source for a multi-byte feature without changing the decoded value. Incomplete or unknown locations cannot be located or bookmarked.

In a comparison, choose **A** or **B**, then **View → Option panel**. Confirm the Table layout separately for each BIN source. The panel identifies the active side, original file, and comparison base. If the file picker moves focus away, your choice waits for the same source to be verified again. You can stop waiting; a changed target requires a new selection. Original source Byte addresses are translated to aligned comparison addresses; changing the display unit does not change the source Byte. The selected feature can be previewed or explicitly located, but the comparison does not allow Byte bookmarks or editing. Changing a source or its base may require confirming the layout again. Unavailable source bytes and incomplete storage units are not populated from the other side. Return to a normal BIN tab to edit or create bookmarks.

With the Option panel visible, select a HEX or ASCII byte to find its contributing features. Right-click **View this Byte’s Option** to query the clicked byte without collapsing an existing selection; the keyboard context menu queries the cursor. Choose a physical bit or **All bits**, and **Clear byte filter** to browse all features again.

Choose **Add Byte bookmark**, check the document, byte, bits and name, and confirm. This adds only that byte without moving the selection or replacing an existing mark. Changing the layout or unloading a Table never moves fixed bookmarks; F2 and Shift+F2 still navigate them.

### Make a one-bit feature

1. Choose **New blank** and enter a **Table name**. To continue an existing definition, use **Open Table…** and select a `.bopt.json` file.
2. Choose **Add feature**. Enter `Beacon`, address `0x31` and source bit `0`. The first address space defaults to eight valid bits per address. Choose **Done**.
3. Choose **Add option**. With **BIN** selected, enter `0` and the option name `Off`. Choose **Done**. Repeat with `1` and `On`.
4. Choose **Save** and give the file a name such as `Beacon.bopt.json`. Reopen it with **Open Table…** to see both options.

### Edit mappings and values

Use **Ctrl+F** to filter features by name. You can keep typing in the filter while a changed field is being validated. Save after validation finishes. If a field is rejected, the first rejection returns focus to that field. You can choose the filter again to browse, but correct or revert the rejected draft before saving. Select a feature to edit its name, description or mapping. Bit 0 is the least significant. For a single address, `[3:2]` assigns bits 3 and 2 to destination bits 1 and 0. Open **Advanced** when adding a feature to choose the space, valid bits for a new space, width or additional segments. For several segments, enter the total width and pair every source bit with a destination bit in the same position. Each destination must occur once.

Select an option and choose **Edit value** to change its rule. Choose binary, decimal or hexadecimal explicitly if Auto is ambiguous. Binary input must fill the feature width. A pattern such as `01x` matches `010` and `011`. Check **Confirm wildcard pattern** to use it. Rules for the same feature cannot overlap. Opening an existing rule and choosing **Done** without changes keeps its original value.

Use **Add field** to create a text field for features or for individual options. Under **Custom fields**, select a field and check the item name before entering text. Leading zeros and line breaks are preserved. **Set empty** records an empty string. **Unset** removes the value for this item. Removing the field affects all its values. You cannot remove fields linked to source batches.

### Review issues and try values without a BIN

Choose **Review issues** to expand the pending count. Filter by status, category, impact or current feature. Select a row to see the current value, proposal, original sheet, cell, merged range, stored value, display text and formula status. **Go to field** clears a feature filter if needed and selects the affected field. An unresolved mapping limits address lookup; unresolved option rules do not affect other confirmed rules. Text issues do not disable unrelated options.

Choose **Adopt proposal** when the proposed content is correct. **Keep source only** preserves evidence without activating the proposal. Where a field needs correction, edit it first, then **Confirm current correction**. For an ambiguous address, choose the displayed HEX or stored DEC interpretation from the source evidence; it prefills the mapping editor for your confirmation, without changing the table yet. A mapping still needing essential information cannot be hidden as resolved. For compatible additions or supplementary text, select proposals and review the batch before confirming; the whole decision is one undo step. If the decisions conflict, nothing is applied. Choices in each proposal’s source fields remain available while switching between proposals. Batch confirmation lists the source associations; changing a selection or source requires reviewing the batch again. Source baselines are recorded only for traceable source fields: verify any offered source ownership, or leave the field without a baseline. A confirmed correction can keep an original formula without a cached value or an error cell as its source by explicitly selecting the corresponding evidence when offered. This records the original source type, not a new usable value. Old source baselines are not replaced by current manual values. Pending items may remain in a saved Table; no spreadsheet is needed to reopen and review it.

Choose **Manual lookup**. Select a feature and enter its exact binary value, or select HEX/DEC explicitly. For **Address data**, choose an address and enter its complete unsigned value (HEX by default). The bit diagram identifies source bits used by the feature and their destination bits; clicking a bit flips that trial bit only. For multiple addresses, enter each separately. Missing segments show unknown bits rather than zeros. With an unresolved mapping but known feature width, function-value lookup is still available. A matching confirmed rule shows its option, description and extra fields; a matching unadopted proposal is marked pending. Invalid or too-wide input clears the old result.

Trial data, viewing source evidence and filtering do not modify the definition or BIN. The invalid draft stays visible for correction: you may inspect evidence and try values, but navigation and review decisions that change the definition are disabled until the draft is repaired or reverted. A save still validates the draft first. Switching to different value input or a different radix clears incompatible trial values.

### Apply or cancel edits

- Enter or leaving a single-line field applies the change in memory. In a multiline field, Enter inserts a line break. Tab and Shift+Tab move focus. For related fields, choose **Done** to apply them together. Correct invalid input before saving.
- Esc dismisses the topmost prompt or cancels the current input. F1 opens Help. **Ctrl+Z** and **Ctrl+Y** or **Ctrl+Shift+Z** act on text while typing and on the table after leaving the field. A confirmed removal also removes dependent entries. Undo restores them together.
- A star marks unsaved work. **Pending** counts items awaiting review. They can remain in a saved file. Editing a current value preserves its original source baseline. A table may contain original source text, so check it before sharing.
- **Ctrl+W** requests closing this window. When prompted, choose **Save**, **Discard and continue** or **Back**. Background documents retain their own edits.

### Save or recover a table

**Ctrl+S** saves this table. **Ctrl+Shift+S** saves under another name and switches to the new file after verification. Confirm an overwrite only after checking the destination. If the original changed or disappeared, keep your edits by saving to a new name.

If the outcome is unknown or the file was written but still needs verification, choose **Recheck without writing** or save under a fresh name. A cleanup warning after a verified save does not require another write. If a leave or exit request was waiting, review the warning and choose **Back** to inspect temporary files or **Continue leaving**. **Stop waiting** leaves the background task running. Once a save starts committing, wait for the result.

Choose **Check temporary files…** in the editor or **File → Check for leftover temporary files… → Option Table**. Specify the original folder and file name even if the file is missing. Compare the main file and the recovery copy. Only a complete, verified copy can be saved under an unused name. Use **Open Table…** to open that copy. The check leaves the original and temporary files in place.

<a id="checksum"></a>
## Whole-file and selection checksums

Open **Tools → CRC / Checksum** on a source tab, including a read-only or untitled document. Each tab starts with **Whole file** and CRC-32/ISO-HDLC. Select one method, expand **Parameters** to check it, then press **Calculate**. The window adjusts to the result and scrolls when space is limited. **Fixed selection** captures both endpoints in byte addresses. Moving the cursor leaves the range unchanged. Use **Capture again** to replace it. Changing the range or method clears the result and withdraws a waiting calculation. Calculate again after changes. After editing, undo or redo, capture a fixed range again.

### Which Bytes are counted?

BIN starts at offset zero. Intel HEX spans the lowest through highest defined address. The calculation includes unsaved edits and visits each defined byte once in ascending address order. It skips gaps, including those at the ends of a fixed range, and excludes record text and metadata. The counted and skipped byte totals add up to the span. Empty files and ranges containing only gaps have no result. A single defined 00 gives a valid Checksum8 of `0x00`.

### First checksum: nine-byte practice

Create a practice document rather than opening real firmware.

1. Choose File → New and set the size to 9 Bytes.
2. Open sequence write (Enter), enter `31 32 33 34 35 36 37 38 39`, then overwrite all 9 Bytes.
3. Choose Tools → CRC / Checksum, select Whole file and CRC-32/ISO-HDLC, then Calculate.
4. Expect `0xCBF43926`, 9 Bytes counted and 0 skipped. If different, check the nine input bytes and method. Do not include a newline.

### CRC parameters (reference)

| Parameter | CRC-16/MODBUS | CRC-32/ISO-HDLC |
| --- | --- | --- |
| Bits | 16 | 32 |
| Poly | 0x8005 | 0x04C11DB7 |
| Init | 0xFFFF | 0xFFFFFFFF |
| RefIn / RefOut | true / true | true / true |
| XorOut | 0x0000 | 0xFFFFFFFF |
| ASCII `123456789` | `0x4B37` | `0xCBF43926` |

The example uses nine bytes without a newline. MODBUS displays the numeric value in normal order. Checksum8, Checksum16 and Checksum32 sum unsigned bytes and keep the low 8, 16 or 32 bits. For `FF 02`, the results are `0x01`, `0x0101` and `0x00000101`. **Copy result** sends just the displayed hexadecimal value, including leading zeros. Calculation leaves the document and clipboard unchanged.

Esc or closing the window hides it. Use the status bar to withdraw a waiting calculation or cancel a running one. Wait for it to stop before changing parameters. Return to the source tab to review its result. A memory document uses the current tab contents even if the disk file changed. If a paged source fails verification, check it again or reload it.

<a id="inspector"></a>
## Data inspector and C arrays

Choose **View → Data inspector** in an editable, read-only or comparison tab. The right panel shows unsigned 8-, 16- and 32-bit values at the cursor in decimal and hexadecimal. It starts closed on first use and resets to Little Endian at every launch. Byte order affects interpretation only. Tabs share these settings for the session.

### Copy a C array

<a id="op-copy-array"></a>

Choose **Tools → Copy as C array** or use the grid context menu. Check the source, range and total, then press **Copy** to send the entire selection. Gaps or more than 1 MiB of raw data prevent copying. Use export (Ctrl+E) instead. Ctrl+C still copies HEX. HEX copy and paste each allow 4 MiB.

### Byte order example

In ascending address order, `0x1234` is stored as `34 12` in Little Endian or `12 34` in Big Endian. The same bytes `34 12` read as `0x1234` or `0x3412`, respectively.

At the first byte of `12 34 56 78`, the 16-bit value is `0x3412` in Little Endian and `0x1234` in Big Endian. Inspection extends beyond the selection. Each width reports gaps, pending reads or insufficient data independently. Comparisons use the active side. Subtract that side’s base from the comparison address for BIN offsets. Intel HEX addresses stay absolute.

### Review the selection and preview

Right-click inside a selection to keep it or on another valid byte to select only that byte. Shift+F10 uses the focused cell. Copy includes unsaved edits in ascending byte order regardless of drag direction or 1/2/4 B display units. Up to 32 B are shown in full. Longer previews show the first and last 16 B and the omitted count. Press Esc to cancel. Wait for “Copied as C array” before switching tabs. Output uses up to 16 items per line and cannot be pasted directly as HEX.

```c
const unsigned char data[] = {0x00, 0x35, 0x46, 0xF7};
```

<a id="bookmarks"></a>
## Fixed Byte bookmarks

1. Select the exact Byte to mark.
2. Choose **Search → Bookmarks**, use the grid context menu, or press **Ctrl+F2**. Removing a named mark requires confirmation.
3. Press **F2** or **Shift+F2** to cycle forward/backward, skipping out-of-range marks until their address becomes valid again.

In **Manage bookmarks**, name or rename the current Byte, select a mark to jump to or remove, and confirm before clearing this file. Names are optional. Intel HEX holes within the address span can be marked without defining data. A bookmark does not modify bytes, dirty state or history. Read-only documents support marks; comparison does not.

### Read the displayed address

Manage bookmarks shows both the group address with offset and the exact Byte. For Byte `0x45`:

| Address unit | Display address + offset |
| --- | --- |
| 1 Byte | `0x45 +0` |
| 2 Bytes | `0x22 +1` |
| 4 Bytes | `0x11 +1` |

The grid mark and bottom summary identify the bookmark; when hover is enabled, the summary follows the pointed cell and returns to the cursor when the pointer leaves. Marks stay at the same absolute Byte even after edits or address-unit changes.

### Where marks are saved

Bookmarks are stored by the accepted full path independently of recent files and preferences in bookmarks.json and its one-generation .bak under the current standard or local settings location.

An unnamed document's marks are session-only. On the first compatible save, they transfer only when the destination has no marks; conversion, relocation or an existing destination group does not transfer them. Save As for an already named document always uses the destination's own group after successful adoption; selection export does not change groups. If bookmark storage is unavailable, the firmware result remains separate and the application reports the bookmark save limitation.

<a id="history"></a>
## Undo, Redo and closing

- **Undo (Ctrl+Z):** revert the last completed edit; a half-Byte draft is cancelled first, including from the toolbar.
- **Redo (Ctrl+Y or Ctrl+Shift+Z):** restore an undone edit.

Both are available from the Edit menu or toolbar and apply only to the current tab.

Consecutive
complete Bytes typed in the same mode, with at most 1,000 ms between adjacent
automatic advances and no intervening command, share a history entry.
Each confirmed batch has its own entry. Undo/Redo are per tab, and all size-changing
operations can be undone and redone, including transitions to and from an empty BIN.
All tabs and both stacks together retain at most 200 entries and 512 MiB
of history, evicting whole oldest reachable entries as necessary after
a successful preparation. A too-large single entry is rejected without
modifying content. History is not saved to disk.

### Understand the modified marker

Orange underlines mark actual differences at the **same Byte address**
compared to the opened snapshot or the initial fill of an unnamed document.
New tail Bytes always receive a marker. Insertion does not automatically mark
every shifted Byte if its value at that address is unchanged. Deleted baseline addresses have no visible cell but remain tracked. Returning to the
baseline removes the marker; evicting history does not. Opened source tabs
are unsaved when their length or contents differ from their baseline. Unnamed
tabs remain unsaved even at their original contents.

<a id="save"></a>
## Save and close

**Ctrl+S** saves the current editable tab. You can also use File, the toolbar
or the tab’s context menu. Check the path when names match.

### Save a copy

1. Press **Ctrl+Shift+S** or choose File → Save As. Choose a folder and enter one file name.
2. Check the destination, name and format. Expand **Location** to copy the full path. **Preview** is optional and shows output size and changes without writing.
3. Press **Save** directly for an ordinary new file. If conversion, gap filling, history or bookmark consequences first appear, review them and press Save again. Replacing an existing file requires separate approval. Editing inputs invalidates the plan.

Save As switches the tab to its new path; later Ctrl+S saves there. The extension does not change the format. A first save uses the same folder, name and preview steps.

### Convert or relocate

Use **File → Save in another format** or the same Save As dialog to select the format explicitly. Use a different path for conversions and moves. Review warnings in the preview before confirming.

- Intel HEX preserves gaps. Leave the hexadecimal start blank for original addresses
  (zero for BIN), or enter a byte address such as 0 to move all segments together.
  For relocated HEX, confirm that 03/05 execution addresses stay unchanged.
- BIN starts at the first defined byte. Internal gaps become real bytes (FF
  at installation, or the applied gap fill/another 00–FF value). Execution records are omitted. Above 256 MiB the tab
  becomes paged and read-only.
- Keeping format and addresses preserves position and history. A successful
  change resets only this tab’s undo and redo and selects its first byte, if any.
  Comparisons retain their pair, using absolute HEX addresses or a new BIN
  base of zero. You can set a different BIN base.

### Backup and written-file verification

**File → Save options for this file** offers independent verification and a
single .bak generation. Both use the applied file defaults (off at installation). Backup applies only when
replacing the original. If a required backup fails, the original stays in place.
An unchanged original needs no rewrite. If another program changed the file,
save a copy to keep both versions. Review the version before explicitly replacing
it, recreating a missing file or reloading. Reload discards the tab’s history.
If the result is uncertain, recheck it before trying again. For a completed write
with adoption pending, **File → Recheck file and update tab** checks the saved file
without writing again.

### Close or exit with unsaved edits

<a id="op-unsaved-close"></a>

Closing or exiting lists modified and unnamed files. Save, discard or cancel for
each file in order. Discards take effect together at the end. Cancelling or a
failure keeps all tabs and leaves earlier saves in effect. After a cleanup
warning, inspect the path and choose Continue or Return to editing.

<a id="export"></a>
## Export and recovery

**File → Export selection (Ctrl+E)** writes selected Bytes to a different file without changing the source path, original contents, history or unsaved edits.

### Export a selection

1. Select bytes on a regular, new or read-only tab. Choose **File → Export selection** or press **Ctrl+E**. You can also right-click a data byte or use Shift+F10 or the Menu key in the grid. Right-clicking outside the selection selects that address. At an undefined address you can still search, go to an address or select a range. Copy and export are unavailable from that menu. For a selection spanning gaps, use File or Ctrl+E.
2. Choose a folder and enter one file name. The extension does not select the format. BIN starts at the first defined byte and fills internal gaps with the applied gap fill (FF at installation). Intel HEX preserves gaps and addresses. Enter a hexadecimal start such as 0 to relocate the first defined byte. Both formats trim outer gaps and omit execution start records.
3. Optionally enable verification for this export. Preview the size, addresses and gap counts. Waiting for another job never sends the export automatically. Confirm the preview and answer any previous-snapshot and overwrite questions separately. Choose a different file from every open source.
4. Watch the result before closing. For a long export, use **Cancel output job** in the status bar. The floating window shows details. Once commit begins, wait for the result. A warning can mean output already exists. If the result is unknown, recheck from File before retrying. Even exporting all bytes leaves your path, history and unsaved edits unchanged. No backup is created.

### Export from a comparison side

In a comparison, select bytes on A or B. File and Ctrl+E start with the active side. The grid menu uses the side and data byte you clicked, keeping the range if you clicked inside it. The export uses current in-memory bytes, including unsaved edits. Check the source path and both byte ranges. A BIN file uses its original offset for Intel HEX output by default, even when the comparison base differs. Intel HEX uses absolute addresses.

Switching sides in the dialog keeps only the folder and verification choice. It resets the name and format to the new source defaults, clears the start and restores the applied gap fill (FF at installation). Preview again and confirm. Neither side can be overwritten. The active side and selections stay in place.

### Inspect leftover temporary files

For table definitions, follow the [Option Table recovery steps](#option-table). For BIN / HEX, reopen the destination or choose **File → Check for leftover temporary files** and specify its folder and name even if the file never appeared. Review the record and any conflicts. **Later** leaves the files in place. Copy a remnant as raw bytes to a new name before deleting it. An incomplete HEX copy remains incomplete. Confirm each deletion separately, then remove the empty record. Recheck after a conflict. Start a new export explicitly when ready.

<a id="external-change"></a>
## Changes on disk

Returning to the window, a file tab or a comparison checks named sources in the background. When a file changes on disk, the **File on disk changed** reminder identifies the file, reason, unsaved state and consequences of reload.

### Keep the current content or reload

1. Read the file name and path, and check whether you have unsaved edits.
2. Choose **Keep current content** (or Esc or the close button) to return to the existing tab. The bottom status keeps the Check again and Reload actions. The same observed change is not shown again automatically.
3. Choose **Reload** to use the same original format and requested read-only status. Confirm **Discard and reload** explicitly if there are unsaved edits.

**Warning:** only a successful reload replaces the contents, clears this tab's undo and redo history, and reapplies the size limit. Returning, cancellation, a load error or another change on disk leaves the old tab intact. Saving checks the original again before replacing it. Save a copy if you want to keep both versions.

### Deleted files, failed checks and read-only comparisons

- In a comparison, check the identified side A or B and choose **Show document** to act on the source document.
- If a file was deleted or the check failed, restore access and select **Check again**. A small read-only file retains its original snapshot. BIN and Intel HEX over the editing limit stop serving invalid data and require a reload even after the path is restored.
- This metadata check can miss same-size edits with restored timestamps. If busy, retry after work finishes.

<a id="busy"></a>
## Busy, cancellation and errors

One large job can run alongside one visible read. Scroll to request the latest
view or switch tabs to make a small, independent edit. A large change such as
inserting one Byte at the start of a long file may need to wait. Review the
input and submit it again yourself when the busy job finishes.

### Choose while busy

When opening another file, choose **Wait then open**, **Cancel current then open**
when available, or **Return**. Opening, searching, comparing, calculating checksums, saving and exporting share one waiting slot. **Cancel queued request** removes just
that request. A format question keeps its place until answered. If the selected
file changes or disappears while waiting, select it again. Moving to another
tab or editing there keeps the new file from taking focus.

For files with the same name, check the folders shown in the progress and waiting rows. Hover over either row or **Cancel queued request** to see the full path.
If a path cannot be shown as Unicode, look for a quoted path with escapes such as `\xFE`. A literal leading quote is escaped too.

### Progress and errors

After 300 ms, check the operation, source, stage and elapsed time above the
status summary or in the operation window. A percentage applies to the current
stage. Sparse edits show **Working** when no Byte total is available.
If a new error arrives while you hold **Dismiss message**, review the list and click again.
Choosing **Return** at the close prompt lets a pending copy finish if its source and selection are still valid.

### Cancel safely

**Cancel** takes effect before commit and cleanup must finish before
handoff. It cannot interrupt an OS call, recall a delivered clipboard write
or undo a committed edit.

After an edit is cancelled or fails, Return to original settings explicitly returns to the unchanged original document and recomputes the preview; if the target has changed, the old settings cannot write to it.

### Close while busy

<a id="op-busy-close"></a>

To close a busy tab or window choose Return,
Wait then close, or Cancel work then close when available. Closing all tabs or exiting withdraws the waiting request once you confirm. Wait for any pending Cut to reach the clipboard before leaving. A genuine error during shutdown
is displayed for acknowledgement before exit. If a paged source is changed or
cannot be verified, check again and reload. An ordinary read failure allows
retry. Previous tabs are retained after a failed or cancelled open. Source identity and snapshot metadata are
checked again before accepting an open. Memory-loaded files
show that snapshot; reopening a verified unchanged source retains its tab. Use Reload for a new snapshot. Reloading does not write the source.

The window starts empty. Grid cut is not provided. Preferences are saved independently.

<a id="settings"></a>
## Interface language

Choose **View → Settings**, or press **Ctrl+,** to open the last category.

### Adjust the manual font size

1. Open **View → Settings → Appearance**.
2. Choose **Manual font size**: 14, 16, 18 or 20 (default **16**).
3. Choose **Apply** to save and keep Settings open, or **OK** to save and close.

This option affects the manual and contextual Help, not the grid or other controls.

### Other appearance settings

Choose Appearance, Editor, Comparison or File defaults. Language and theme are in Appearance; display options continue to use the same settings window. System uses the language detected at launch; explicit language/theme choices remain after restart when saved. Interface, data and manual font sizes are independent. **Cancel** (or Escape) restores the last applied values. Reset page and Reset all change the draft
only. New documents and new comparisons use the applied defaults; existing
documents and the current comparison keep their own unit and arrangement.

### Toolbar and saved preferences

The toolbar uses line icons with localized hover names and shortcut hints.
Use **View → Toolbar** to hide or show it; the selection is remembered.
The main menu and shortcuts remain available when the toolbar is hidden,
including **View → Address unit** for the active document. Settings and
window layout are stored separately in `settings.json` and `state.json`
in the active standard or local settings directory. If settings
cannot be saved, the window reports the error; where safe, **Use for this
session** applies values without claiming a persistent save. Native picker
controls and OS details may still use the operating system language.

Offline Help is available from the Help menu.

### System language

The editor samples the system language at startup. Windows uses the preferred
UI language. Linux checks `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` in that
order. Chinese locales use Traditional Chinese. Other or unavailable locales
use English. A missing translation falls back to the complete English message.

<a id="file-defaults"></a>
## File defaults

Set defaults in **View → Settings → File defaults**.

| Option | Default at installation |
| --- | --- |
| New-file fill | 20 |
| Gap fill | FF |
| Backup original | Off |
| Verify after writing | Off |

Use complete two-digit HEX values. Newly opened operations capture applied defaults; individual changes do not alter settings. Save As never backs up the original; selecting the same original and accepting a switch to normal Save restores the earlier operation backup choice. In the comparison export dialog, switching side retains verification, resets gap fill to the applied default, and requires a new preview.

In **Editor**, choose 16 or 32 Bytes per row and grid lines following the address unit or each Byte. Dark-mode data uses white text. The sequence panel uses the bottom region when space is sufficient, otherwise floats with the same draft.

<a id="configuration"></a>
## Standard and local settings modes

**Help → About BinEditor Tool → Settings mode** shows the mode selected at startup. **Standard mode** is the default and uses the system user directory. To use **Local settings mode**, place an empty `local-config.flag` file beside the executable before launch. On Linux AppImage, place it beside the downloaded AppImage, even when using temporary extraction. Remove the new flag and restart to return to Standard mode. Changing the working directory has no effect.

Local settings mode displays **Local settings** at the right of the main menu bar when space permits. Hover for a description; it is not a mode switch. Both modes can always be checked in About.

Only the new flag enables this mode. The old `portable.flag` and an existing `config/` directory do not enable Local settings mode by themselves. Existing files are not moved or deleted; when using the same `config/` directory, its settings are read as before. If the flag is a directory or cannot be verified, the application reports the setting location problem, displays Session only in About and does not silently switch elsewhere.

The two locations keep separate `settings.json`, `state.json` and `bookmarks.json` files and backups. Multiple instances using the same location still share those files.

| Mode | State file |
| --- | --- |
| Windows — Standard mode | `%APPDATA%\bineditor-tool\state.json` |
| Linux — Standard mode | `$XDG_CONFIG_HOME/bineditor-tool/state.json`, or `$HOME/.config/bineditor-tool/state.json` if XDG_CONFIG_HOME is missing, empty or relative |
| Local settings mode | `config/state.json` beside the executable or external image |

### Restore window layout

**View → Reset window layout** restores the normal window (1920 × 1080 logical points, space permitting), closes the inspector, resets its width to 230 and restores the automatic difference list height. It keeps the four folders, current byte order, open documents and edits. Startup restores the normal size, outer position in physical pixels where supported, maximization, inspector visibility and both panel sizes. A missing monitor or changed scaling can adjust placement. On Wayland the compositor may choose the position.

### Remembered folders

Open, Save As (including first save), file import and selection export each remember the last successful folder. Pickers prefer an explicit choice in the current draft, then that operation’s available folder, then the original default. Native dialogs may override the starting location. Saving in place or cancelling does not change it. No files reopen. Document data, tabs, clipboard, language, theme and tool choices stay out of the state file.

### Saving settings and recovery

Window changes are combined after about one second; deliberate recent-list changes are saved promptly. All pending state is flushed on exit. A valid previous state can be recovered from `state.json.bak`, independent of document backup options. A damaged original is kept as `state.json.damaged-…` before rebuilding. A newer version, external replacement or unsafe location can block saving for this session. Check the warning and folder permissions. The editor never switches folders automatically.

If another instance has already updated the primary or backup state file, the editor protects that version and will not overwrite it. Automatic updates continue in this session with a one-time status message about the affected recent files or window state. Opening a document is not blocked by this state conflict. If an explicit recent-file removal or confirmed clear cannot be saved, you are warned that the change applies only to the current list and old entries may reappear after restart.

At exit, any remaining unsaved state still requires a decision. Retry a failed write when retry is available, or leave without saving the affected window state and recent files. Neither choice repeats a document save.

<a id="shortcuts"></a>
## Keyboard shortcuts

### Files and tabs

| Key | Action | Context |
| --- | --- | --- |
| Ctrl+O | Open file | Workspace |
| Ctrl+N | New BIN | Workspace |
| Ctrl+W | Close active tab or table editor | Workspace or Option Table |
| Ctrl+Tab | Next tab | Workspace |
| Ctrl+Shift+Tab | Previous tab | Workspace |
| Ctrl+S | Save | Editable file or Option Table |
| Ctrl+Shift+S | Save As | Editable file or Option Table |
| Ctrl+E | Export selection | Document / comparison |
| Ctrl+I | Import | Editable file |

### Editing and history

| Key | Action | Context |
| --- | --- | --- |
| Ctrl+C | Copy text or HEX | Focused field or grid |
| Ctrl+V | Paste text or HEX | Focused field or editable grid |
| Ctrl+Z | Undo | Editable grid, Option Table or text field |
| Ctrl+Y | Redo | Editable grid, Option Table or text field |
| Ctrl+Shift+Z | Redo | Editable grid, Option Table or text field |
| Ctrl+R | Repeat write | Editable document |
| Insert | Toggle overwrite/insert | Editable HEX grid |
| Enter | Enter HEX sequence | Editable HEX grid |
| Delete | Delete selection | Editable HEX grid |
| Backspace | Cancel half-byte input | Focused grid |

### Navigation and selection

| Key | Action | Context |
| --- | --- | --- |
| Ctrl+G | Go to | Document / comparison |
| Ctrl+Shift+G | Select range | Document / comparison |
| Ctrl+A | Select all | Focused field or grid |
| Left / Right / Up / Down | Move cursor | Focused grid |
| Shift+Left / Right / Up / Down | Extend selection | Focused grid |
| Home / End | Move to row boundary | Focused grid |
| Ctrl+Home / Ctrl+End | Move to first/last Byte | Focused grid |
| PageUp / PageDown | Move by page | Focused grid |

### Find and replace

| Key | Action | Context |
| --- | --- | --- |
| Ctrl+F | Find HEX, search the manual or filter features | Active page or Option Table |
| F3 | Next match | Active page |
| Shift+F3 | Previous match | Active page |
| Ctrl+H | Replace HEX | Editable document |

### Comparison and bookmarks

| Key | Action | Context |
| --- | --- | --- |
| Ctrl+M | Choose comparison | Workspace outside Help |
| F7 | Next difference | Comparison |
| Shift+F7 | Previous difference | Comparison |
| Ctrl+F2 | Add / remove bookmark | Document grid |
| F2 | Next bookmark | Document grid |
| Shift+F2 | Previous bookmark | Document grid |

### Interface and context

| Key | Action | Context |
| --- | --- | --- |
| Shift+F10 | Context menu | Focused grid |
| Ctrl+, | Settings | Workspace |
| F1 | Contextual Help | Active context |
| Esc | Cancel topmost interaction or collapse selection | Focused context |
| Menu | Context menu | Focused grid |
