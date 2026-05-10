# PDFOrganizer

PDFOrganizer is a terminal UI for sorting PDFs by previewing their pages and moving each file into a named destination folder.

The app is written in Rust with [ratatui](https://ratatui.rs/) for the TUI, [ratatui-image](https://github.com/ratatui/ratatui-image) for terminal image rendering, `pdfium-render` for PDF previews, and `rfd` for native folder pickers.

## Agentic coding

This project was completed fully with **agentic coding**.

The implementation, preview integration, tests, and documentation updates were all carried out through an agent-driven development workflow rather than manual step-by-step editing alone.

## What the app does

PDFOrganizer is built around a simple workflow:

1. Add one or more destination folders and give each one a short nickname.
2. Pick a folder that contains PDFs.
3. Review the rendered preview of the selected PDF.
4. Move a PDF into one of the saved destinations.

This is useful for triaging downloads, scans, invoices, forms, or any other batch of PDFs that need manual sorting.

## Terminal workflow

The UI is keyboard-driven. Actions are shown directly in the interface as hotkey hints.

### Main controls

- `Q` quit
- `Tab` switch focus between the PDF list and destinations list
- `A` add a destination
- `D` remove the selected destination
- `F` select the source folder
- `M` move the selected PDF
- `Space` collapse or expand the destinations panel
- `Up` / `Down` move through the focused list
- `Left` / `Right` switch preview pages for the selected PDF

### Popup controls

- **Add destination popup**
  - Type the nickname directly
  - `Enter` save
  - `Esc` cancel
  - `Backspace` delete a character
- **Move PDF popup**
  - `Up` / `Down` choose a destination
  - `Enter` confirm the move
  - `Esc` cancel

## How the app works

### 1. Destination management

The left side of the TUI contains the **Destinations** panel.

- `A` opens a native folder picker.
- After you choose a folder, the app creates a temporary pending destination.
- You must enter a nickname before saving it.
- Nicknames must be unique.
- `D` removes the currently selected saved destination.

Important behavior:

- Destinations persist across restarts.
- They are stored as JSON in the user's local app data folder under `PDFOrganizer\destinations.json`.
- The app resolves that folder with `dirs::data_local_dir()`.
- On Windows, that typically resolves to a path under `%LOCALAPPDATA%\PDFOrganizer\destinations.json`.
- Saved destinations are loaded automatically when the app starts.
- Adding or removing a destination immediately rewrites the JSON file.
- If the storage path cannot be resolved, or the JSON file cannot be read or parsed, the app starts with an empty destination list and shows the error in the destinations panel.

### 2. Folder selection

Press `F` to choose the folder you want to organize.

When a folder is selected, the app:

- stores the selected path,
- scans that folder,
- keeps files whose extension is exactly lowercase `.pdf`,
- ignores non-PDF files.

Current limitations:

- The scan is **not recursive**; only the selected folder is checked.
- Files named with uppercase `.PDF` are currently not included.

### 3. PDF preview rendering

The TUI keeps the PDF list in the left panel and shows the selected PDF preview in the right panel.

- Every page of the selected PDF is rendered, not just the first page.
- `Left` and `Right` switch between rendered pages.
- While rendering is still in progress, the preview panel shows **Rendering preview...**.
- If rendering fails, the panel shows the failure and the PDFium error message.

Rendering details:

- Preview rerenders are debounced by 1 second after a terminal resize.
- Rendered pages are capped to a maximum height of 1080 pixels.
- Landscape pages are rotated to improve preview readability.
- Rendering is generation-based, so stale render results from an older resize are ignored.

### 4. Terminal image support

PDF previews are displayed with `ratatui-image`.

- The app uses `Picker::from_query_stdio()` when possible to detect terminal image protocol support.
- If protocol detection is unavailable, it falls back to `Picker::halfblocks()`.
- That means previews can still render in plain terminals, while terminals with supported graphics protocols can display richer images.

### 5. Moving a PDF

Press `M` on the selected PDF to open the move popup.

When a destination is chosen, the app tries to move the file into that destination folder.

Move behavior:

- The destination file name stays the same.
- If a file with the same name already exists in the destination, the move is rejected.
- The app first tries a filesystem rename.
- If rename fails, it falls back to copy-then-delete.
- If the move succeeds, the PDF is removed from the on-screen list immediately.
- If the move fails, the error is shown in the destinations panel.

## UI layout

The TUI is organized into:

1. a destinations panel,
2. a source-folder panel,
3. a PDF list panel,
4. a preview panel,
5. popups for naming destinations and confirming moves.

## Project structure

```text
Cargo.toml          Dependencies and package metadata
build.rs            Downloads and stages the PDFium runtime library
src\main.rs         Ratatui application loop, keyboard handling, and UI rendering
src\destination.rs  Destination management, JSON persistence, and file-moving logic
src\pdf_proc.rs     Folder scanning and PDF rendering
src\main_tests.rs   App-level tests
```

## Destination storage format

Destinations are stored in a JSON object with a `destinations` map keyed by nickname.

Example:

```json
{
  "destinations": {
    "Invoices": "C:\\Users\\You\\Documents\\Invoices",
    "Archive": "D:\\PDF Archive"
  }
}
```

This file is managed by the app. Editing it manually is possible, but invalid JSON will prevent the saved destinations from loading.

## Build requirements

You need:

- a recent Rust toolchain with Cargo,
- an internet connection on the first build so `build.rs` can download PDFium,
- a supported target platform for the bundled PDFium binaries:
  - Windows x64 / x86 / ARM64
  - Linux x64 / x86 / ARM / ARM64
  - macOS x64 / ARM64

On Windows, installing Rust through [rustup](https://rustup.rs/) is the easiest setup.

## How the build works

This project depends on the native PDFium library for rendering PDFs.

The application code also uses:

- `dirs` to locate the user's local app data directory,
- `serde` and `serde_json` to serialize and deserialize destination data,
- `rfd` for native folder pickers,
- `ratatui` and `crossterm` for the terminal UI,
- `ratatui-image` for rendering previews inside the terminal,
- `pdfium-render` for PDF preview generation.

During `cargo build`:

1. `build.rs` detects the current target OS and architecture.
2. It chooses the matching prebuilt PDFium archive.
3. It downloads that archive from the `bblanchon/pdfium-binaries` GitHub release.
4. It extracts the platform library:
   - `pdfium.dll` on Windows
   - `libpdfium.so` on Linux
   - `libpdfium.dylib` on macOS
5. It copies that library into the Cargo profile output directory so the built app can load it at runtime.

The downloaded library is cached under the target profile directory, so later builds can reuse it.

At runtime, the app first tries to load PDFium from the executable's directory. If it is not there, it falls back to a system-installed PDFium library.

## Running the app in development

```powershell
cargo run
```

Run it from a terminal. The app uses the terminal screen directly and temporarily restores the terminal when it needs to open a native folder picker.

## Building a release binary

```powershell
cargo build --release
```

On Windows, the main executable will be:

```text
target\release\PDFOrganizer.exe
```

The matching PDFium runtime library must stay next to the executable when you distribute or move the app.

## Running tests

```powershell
cargo test
```

The repository includes tests for:

- destination creation and validation,
- destination JSON persistence and reload behavior,
- move behavior,
- folder scanning,
- resize and rerender behavior,
- PDF rendering on a minimal generated PDF,
- TUI construction for major states.

## Notes and current limitations

- Only files ending in lowercase `.pdf` are detected.
- The folder scan is not recursive.
- The app is designed for manual review and sorting, not automatic classification.
- Large or complex PDFs may take longer to render because every page is previewed.
- The preview panel shows one selected page at a time instead of stacking every page from every PDF on screen.
- Destinations are persisted, but the currently selected source folder is not.

## Typical usage example

1. Launch the app in a terminal.
2. Add destinations like `Invoices`, `Contracts`, and `Archive`.
3. Select a folder full of downloaded PDFs.
4. Move through the PDF list and inspect the preview.
5. Move each file into the correct destination.

That leaves the source folder progressively cleaned up while keeping the review process visual and manual.
