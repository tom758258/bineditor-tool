# BinEditor Tool — Desktop user guide

[繁體中文](USER_GUIDE.zh-TW.md) · [Project](../../README.md)

## Open and switch files

Use File → Open, Ctrl+O, the toolbar or the empty workspace. Choose Auto,
Binary or Intel HEX and whether to request read-only access, then choose a
file with the native picker. Auto recognizes `.bin` and `.hex` without regard
to case. Other extensions (or none) ask for a format. Explicit format takes
precedence; invalid Intel HEX is rejected rather than opened as BIN. If no
file is returned by the native picker, retry; service failure may be
indistinguishable from cancellation on some backends.

Every successful open creates a tab, except when the original source snapshot
can be confirmed (including aliases), which returns to the existing tab with
its original format, permission and selection. If source metadata changes or
identity cannot be confirmed, close the old tab and open again. Hover on a tab for its path, format and access.
Ctrl+Tab / Ctrl+Shift+Tab cycles tabs. Ctrl+W closes the active tab; a tab's
X, middle click or context menu closes that tab. File → Close all returns to
the empty workspace. No files or preferences are saved.

## Edit in memory

Only contiguous BIN with editable eligibility (at most 256 MiB) supports
single-byte overwrite. Explicit Binary .otp/.fpga work the same way.
Requested read-only, capacity read-only and Intel HEX stay browse-only.
Click one HEX cell, then type two 0–9/A–F digits: the first is a draft,
the second commits one Byte and advances one Byte, independent of display unit.
At the last Byte input stops until you reposition. Esc, Backspace, Ctrl+Z,
movement, selection, tab change and focus loss cancel a half-byte draft.
ASCII and multiple selections are not editing targets. Paste, Cut, Delete,
Insert, saving and batch operations are not available in the grid.
Numeric text fields retain normal text editing.

Undo (Ctrl+Z; first cancels any draft) and Redo (Ctrl+Y or Ctrl+Shift+Z)
are available from the Edit menu or toolbar. Adjacent automatic typing
within 1,000 ms between complete changed bytes groups into one undo entry;
other commands break the group. Undo/Redo are per tab. All tabs and both
stacks together retain at most 200 entries and 512 MiB of history, evicting
whole oldest reachable entries as necessary. A too-large single entry is
rejected without modifying content. Underlines mark changed bytes and the
tab dot indicates unsaved differences even if old history was evicted.
Undo or manual overwrite back to the opened value removes its marker.

Memory changes cannot be saved yet. Closing any modified tab, closing all,
or exiting shows Discard / Cancel after any background cleanup; only explicit
Discard loses changes and the tab's history. Cancel is safe. Reopening an
unchanged source already open preserves its edits and history.

## Navigate and select

Each row contains 16 absolute bytes. The unit dropdown selects 1, 2 or 4
bytes per display address. The main column header is the group index and the
optional second tier shows byte indices. HEX and ASCII refer to the same
bytes. `—` means a sparse gap, `··` or blank is outside the file, and `…`
means the value is not available yet. An explicit `FF` remains `FF`.
View switches grid lines, ASCII, hover, current-row highlight, columns,
subcolumns and System / Light / Dark themes. Narrow windows place ASCII
below each HEX row; horizontal scrolling keeps the left address visible.

- Ctrl+G: jump. Choose HEX/DEC and display address or exact Byte address.
  Display addresses locate the first byte of the group; if it is outside the
  document, use Byte mode. A gap inside the document may be selected.
- Ctrl+Shift+G: select range. Choose inclusive end or nonzero length in the
  selected unit. Display group ranges clip only existing edge groups.
  Switching a precise Byte selection to whole groups shows both ranges and
  requires confirmation if expanded.
- Left/Right moves one byte; Up/Down moves one 16-byte row. Home/End moves to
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

The first status line reports inclusive displayed-address endpoints, number
of groups, byte span and (for HEX) defined bytes. Hover shows address, offset
and value in the second line, returning to the cursor when the pointer leaves.

## Busy, cancellation and errors

Opens and read-only/sparse visible reads use background jobs. Editable BIN stays in memory. A second open can wait
or cancel the current open then wait; only one waiting request is retained.
The selected source is checked before waiting and at handoff; a changed or
missing source is rejected and must be selected again.
The progress area above the two status rows appears after a short delay and offers cancellation, which
cannot interrupt pending OS I/O. To close a busy tab or window choose Return,
Wait then close, or Cancel work then close. A genuine error during shutdown
is displayed for acknowledgement before exit. If a paged source is changed or
cannot be verified, close that tab and reopen; ordinary read failure allows
retry. Previous tabs are retained after a failed or cancelled open. Source identity and snapshot metadata are
checked again before accepting an open. Memory-loaded files
show that snapshot; reopening a verified unchanged source retains its tab. Close and reopen for a new snapshot. No source is written.

The window starts empty. Batch editing, copying bytes from the grid, saving,
comparison and persistent settings are not provided yet.
