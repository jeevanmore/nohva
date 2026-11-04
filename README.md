# Nohva

Nohva is a local-first desktop notes application. Notes are stored as ordinary UTF-8 `.txt` files; there is no account, cloud service, or notes database.

## Features

- Tauri 2 desktop application
- Linux build currently tested on Debian 13; Windows and macOS are planned targets
- Two-pane interface with a date-grouped, collapsible sidebar
- Multiple independent notes per day
- Automatic saving and manual save shortcut
- Search across note dates and contents
- Plain-text note files organized by year and month
- Editable note titles, with the title stored as a `# Title` heading inside the text file
- Rename and delete actions with confirmation for deletion
- Creation time shown in the sidebar when the filesystem exposes birth time
- Light and dark appearance
- User-selectable local notes directory

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+N` | Create a new note for today |
| `Ctrl+F` | Focus and select the search field |
| `Ctrl+S` | Flush pending autosave and save the current note |

On macOS, the application also recognizes the Command key for these shortcuts.

## Screenshot

![Nohva desktop application](screenshots/nohva-main.png)

## Debian 13 development prerequisites

```bash
sudo apt update
sudo apt install \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl wget file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev
```

Install Node.js 20 or newer and the stable Rust toolchain with Rustup. Then:

```bash
npm ci
npm run tauri dev
```

## Build a Debian package

```bash
bash build-debian.sh
```

The `.deb` package is written under:

```text
src-tauri/target/release/bundle/deb/
```

List the generated package:

```bash
find src-tauri/target/release/bundle/deb -maxdepth 1 -type f -name '*.deb' -print
```

Install it using the actual filename returned by the command:

```bash
sudo apt install ./src-tauri/target/release/bundle/deb/GENERATED_PACKAGE_NAME.deb
```

To uninstall:

```bash
sudo apt remove nohva
```

## Optional AppImage

To build both Debian and AppImage bundles:

```bash
npm ci
npm run build:linux
```

AppImage execution on Debian may require FUSE compatibility libraries. The `.deb` package is the recommended installation format for Debian.

## Notes storage

On first launch, Nohva uses `Documents/DailyNotes` (or `~/DailyNotes` if the Documents directory cannot be resolved). You can choose another local directory using **Notes folder** in the sidebar. The chosen location is remembered in the application configuration directory.

Files are organized as:

```text
DailyNotes/
└── 2026/
    └── 11-November/
        ├── 2026-11-03.txt
        ├── 2026-11-03-002.txt
        └── 2026-11-03-003.txt
```

The first line stores the title as `# Title`; the rest is the note body. These remain ordinary text files and can be opened in any text editor. Editing a note does not change its filename. Renaming changes the title heading, not the filename.

## Important behaviour

- Creating another note on the same day creates the next available numbered filename.
- Deleting a note permanently removes its `.txt` file after confirmation. Keep backups of important notes.
- Creation time is based on filesystem birth-time metadata when available. Some filesystems or files copied from elsewhere may not expose it; those notes show `Time unavailable`.
- Search filters the notes currently discovered under the selected notes folder.
- Notes are not encrypted. Use operating-system disk encryption if you need protection at rest.

## Reliability update (development build)

This source revision includes:

- Atomic note saves using a cross-platform file-writing library. Tested on Debian; Windows and macOS runtime behaviour remains unverified.
- Rejection of symbolic-link note files to avoid following links outside the selected notes folder.
- Explicit errors for unreadable note files instead of silently displaying them as empty notes.
- Reopening the last selected note on startup when that note still exists in the selected notes folder.
- Portable note-creation metadata stored in `.nohva-metadata.json` using paths relative to the selected notes folder.

The application remains compatible with the existing `~/DailyNotes` folder and `.txt` file layout. The Debian package must be built and verified from the current source before treating this revision as a release.
