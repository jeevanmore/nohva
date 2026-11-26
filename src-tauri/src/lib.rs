use atomic_write_file::AtomicWriteFile;
use chrono::{Datelike, Local};
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;

struct AppState {
    notes_dir: Mutex<PathBuf>,
}

#[derive(Serialize, Clone)]
struct NoteSummary {
    date: String,
    path: String,
    content: String,
    created_at: Option<u64>,
}

#[derive(Serialize)]
struct NoteData {
    title: String,
    body: String,
}
#[derive(Serialize)]
struct MigrationResult {
    migrated: usize,
    skipped: usize,
}

fn write_note_atomically(path: &Path, content: &[u8]) -> Result<(), String> {
    let mut file = AtomicWriteFile::open(path)
        .map_err(|e| format!("Could not create temporary note file: {e}"))?;

    file.write_all(content)
        .map_err(|e| format!("Could not write note: {e}"))?;

    file.sync_all()
        .map_err(|e| format!("Could not sync note: {e}"))?;

    file.commit()
        .map_err(|e| format!("Could not commit note: {e}"))?;

    Ok(())
}

fn settings_file() -> Result<PathBuf, String> {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .ok_or("Could not find a configuration directory")?;
    let dir = base.join("DailyNotes");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

fn default_notes_dir() -> Result<PathBuf, String> {
    let settings = settings_file()?;
    if let Ok(raw) = fs::read_to_string(&settings) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(saved) = value.get("notes_dir").and_then(|v| v.as_str()) {
                let path = PathBuf::from(saved);
                if path.is_dir() {
                    return path.canonicalize().map_err(|e| e.to_string());
                }
            }
        }
    }
    let base = dirs::document_dir()
        .or_else(dirs::home_dir)
        .ok_or("Could not find a suitable documents directory")?;
    let path = base.join("DailyNotes");
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Ok(path.canonicalize().map_err(|e| e.to_string())?)
}

fn safe_note_path(root: &Path, supplied: &str) -> Result<PathBuf, String> {
    let candidate = PathBuf::from(supplied);
    let extension = candidate.extension().and_then(|s| s.to_str());

    if !matches!(extension, Some("txt") | Some("md")) {
        return Err("Only .txt and .md note files are supported".into());
    }
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let canonical_candidate = if candidate.is_absolute() {
        candidate
    } else {
        canonical_root.join(candidate)
    };
    let parent = canonical_candidate.parent().ok_or("Invalid note path")?;
    let canonical_parent = parent.canonicalize().map_err(|e| e.to_string())?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("Note path is outside the selected notes folder".into());
    }
    let final_path =
        canonical_parent.join(canonical_candidate.file_name().ok_or("Invalid filename")?);
    if let Ok(metadata) = fs::symlink_metadata(&final_path) {
        if metadata.file_type().is_symlink() {
            return Err("Symbolic-link note files are not supported".into());
        }
    }
    Ok(final_path)
}

#[tauri::command]
fn get_notes_dir(state: State<AppState>) -> Result<String, String> {
    Ok(state
        .notes_dir
        .lock()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned())
}

#[tauri::command]
fn set_notes_dir(path: String, state: State<AppState>) -> Result<(), String> {
    let dir = PathBuf::from(path);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let canonical = dir.canonicalize().map_err(|e| e.to_string())?;

    let settings_path = settings_file()?;

    let mut settings: serde_json::Value = match fs::read_to_string(&settings_path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("Could not parse application settings: {e}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({})
        }
        Err(error) => return Err(error.to_string()),
    };

    let settings_object = settings
        .as_object_mut()
        .ok_or("Application settings must be a JSON object")?;

    settings_object.insert(
        "notes_dir".into(),
        serde_json::json!(canonical.to_string_lossy()),
    );

    save_app_settings(&settings)?;

    *state.notes_dir.lock().map_err(|e| e.to_string())? = canonical;

    Ok(())
}

fn metadata_file(root: &Path) -> PathBuf {
    root.join(".nohva-metadata.json")
}

fn portable_metadata_key(root: &Path, key: &str) -> Result<String, String> {
    let path = PathBuf::from(key);

    let relative = if path.is_absolute() {
        path.strip_prefix(root)
            .map_err(|_| format!("Metadata path is outside the notes folder: {key}"))?
            .to_path_buf()
    } else {
        path
    };

    let mut parts = Vec::new();

    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => {
                parts.push(part.to_string_lossy().into_owned());
            }
            _ => {
                return Err(format!("Invalid metadata path: {key}"));
            }
        }
    }

    if parts.is_empty() {
        return Err(format!("Empty metadata path: {key}"));
    }

    let portable = parts.join("/");

    if !portable.ends_with(".txt") && !portable.ends_with(".md") {
        return Err(format!("Invalid metadata filename: {key}"));
    }

    Ok(portable)
}

fn load_note_metadata(root: &Path) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let path = metadata_file(root);

    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::Map::new());
        }
        Err(error) => return Err(error.to_string()),
    };

    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("Could not parse note metadata: {e}"))?;

    let original = value
        .as_object()
        .ok_or("Note metadata must contain a JSON object")?;

    let mut migrated = serde_json::Map::new();

    for (key, timestamp) in original {
        if timestamp.as_u64().is_none() {
            return Err(format!("Invalid creation timestamp for: {key}"));
        }

        let portable_key = portable_metadata_key(root, key)?;

        if let Some(existing) = migrated.get(&portable_key) {
            if existing != timestamp {
                return Err(format!(
                    "Conflicting timestamps for metadata entry: {portable_key}"
                ));
            }
        } else {
            migrated.insert(portable_key, timestamp.clone());
        }
    }

    if &migrated != original {
        save_note_metadata(root, &migrated)
            .map_err(|e| format!("Could not migrate note metadata: {e}"))?;
    }

    Ok(migrated)
}

fn save_note_metadata(
    root: &Path,
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let path = metadata_file(root);
    let bytes = serde_json::to_vec_pretty(metadata).map_err(|e| e.to_string())?;

    let mut file = AtomicWriteFile::open(&path)
        .map_err(|e| format!("Could not create metadata temporary file: {e}"))?;

    file.write_all(&bytes)
        .map_err(|e| format!("Could not write metadata: {e}"))?;

    file.sync_all()
        .map_err(|e| format!("Could not sync metadata: {e}"))?;

    file.commit()
        .map_err(|e| format!("Could not commit metadata: {e}"))?;

    Ok(())
}

fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn remember_created_at(root: &Path, path: &Path) -> Result<(), String> {
    let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
    let key = portable_metadata_key(root, relative.to_str().ok_or("Invalid metadata path")?)?;
    let mut metadata = load_note_metadata(root)?;
    metadata
        .entry(key)
        .or_insert_with(|| serde_json::json!(current_time_millis()));
    save_note_metadata(root, &metadata)
}

#[tauri::command]
fn create_today_note_with_extension(
    root: &Path,
    extension: &str,
) -> Result<String, String> {
    if !matches!(extension, "txt" | "md") {
        return Err("Unsupported note format".into());
    }

    let now = Local::now();
    let dir = root
        .join(format!("{}", now.year()))
        .join(now.format("%m-%B").to_string());

    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let date = now.format("%Y-%m-%d").to_string();

    // Check both formats when determining the daily note number.
    let first_txt = dir.join(format!("{date}.txt"));
    let first_md = dir.join(format!("{date}.md"));

    if !first_txt.exists() && !first_md.exists() {
        let first = dir.join(format!("{date}.{extension}"));

        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&first)
        {
            Ok(_) => {
                remember_created_at(root, &first)?;
                return Ok(first.to_string_lossy().into_owned());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }

    for number in 2u32..=9999 {
        let base = format!("{date}-{number:03}");

        let txt_path = dir.join(format!("{base}.txt"));
        let md_path = dir.join(format!("{base}.md"));

        // Never reuse a number occupied by either note format.
        if txt_path.exists() || md_path.exists() {
            continue;
        }

        let path = dir.join(format!("{base}.{extension}"));

        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                remember_created_at(root, &path)?;
                return Ok(path.to_string_lossy().into_owned());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }

    Err("Too many notes created for today".into())
}

#[tauri::command]
fn create_today_note(state: State<AppState>) -> Result<String, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    create_today_note_with_extension(&root, "md")
}

fn save_app_settings(value: &serde_json::Value) -> Result<(), String> {
    let path = settings_file()?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;

    let mut file = AtomicWriteFile::open(&path)
        .map_err(|e| format!("Could not create settings temporary file: {e}"))?;

    file.write_all(&bytes)
        .map_err(|e| format!("Could not write settings: {e}"))?;

    file.sync_all()
        .map_err(|e| format!("Could not sync settings: {e}"))?;

    file.commit()
        .map_err(|e| format!("Could not commit settings: {e}"))?;

    Ok(())
}

fn is_valid_note_filename(path: &Path) -> bool {
    if !matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("txt") | Some("md")
    ) {
        return false;
    }

    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let date_part = name.get(..10).unwrap_or("");

    let valid_date_shape = date_part.len() == 10
        && date_part.as_bytes().get(4) == Some(&b'-')
        && date_part.as_bytes().get(7) == Some(&b'-')
        && date_part
            .chars()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());

    let valid_suffix = name.len() == 10
        || name
            .strip_prefix(&format!("{date_part}-"))
            .map(|suffix| !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false);

    valid_date_shape && valid_suffix
}

fn contains_txt_notes(dir: &Path) -> Result<bool, String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;

        if file_type.is_dir() {
            if contains_txt_notes(&entry.path())? {
                return Ok(true);
            }
        } else if file_type.is_file() && is_valid_note_filename(&entry.path()) {
            return Ok(true);
        }
    }

    Ok(false)
}

#[tauri::command]
fn has_legacy_txt_notes(state: State<AppState>) -> Result<bool, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?;


    let result = contains_txt_notes(&root)?;


    Ok(result)
}

fn migrate_txt_notes(root: &Path) -> Result<(usize, usize), String> {
    let mut txt_files = Vec::new();

    fn collect_txt_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();

            if path.is_dir() {
                collect_txt_files(&path, files)?;
            } else if path.is_file()
                && path.extension().and_then(|s| s.to_str()) == Some("txt")
                && is_valid_note_filename(&path)
            {
                files.push(path);
            }
        }

        Ok(())
    }

    collect_txt_files(root, &mut txt_files)?;

    let mut migrated = 0usize;
    let mut skipped = 0usize;
    let mut metadata = load_note_metadata(root)?;

    for txt_path in txt_files {
        let md_path = txt_path.with_extension("md");

        // Never overwrite an existing Markdown note.
        if md_path.exists() {
            skipped += 1;
            continue;
        }

        let txt_relative = txt_path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?;

        let md_relative = md_path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?;

        let txt_key = portable_metadata_key(
            root,
            txt_relative.to_str().ok_or("Invalid metadata path")?,
        )?;

        let md_key = portable_metadata_key(
            root,
            md_relative.to_str().ok_or("Invalid metadata path")?,
        )?;

        // Rename the file instead of copying it.
        fs::rename(&txt_path, &md_path).map_err(|e| {
            format!(
                "Could not rename {} to {}: {e}",
                txt_path.display(),
                md_path.display()
            )
        })?;

        // Move the metadata entry while preserving its timestamp.
        let original_timestamp = metadata.remove(&txt_key);

        if let Some(timestamp) = &original_timestamp {
            metadata.insert(md_key.clone(), timestamp.clone());
        }

        // Save metadata after the rename.
        if let Err(error) = save_note_metadata(root, &metadata) {
            // Restore metadata in memory.
            metadata.remove(&md_key);

            if let Some(timestamp) = original_timestamp {
                metadata.insert(txt_key.clone(), timestamp);
            }

            // Attempt to roll the file rename back.
            if let Err(rollback_error) = fs::rename(&md_path, &txt_path) {
                return Err(format!(
                    "Metadata update failed: {error}. \
                     Additionally, rollback failed: {rollback_error}. \
                     The migrated file remains at {}",
                    md_path.display()
                ));
            }

            return Err(format!(
                "Metadata update failed; file was restored to {}: {error}",
                txt_path.display()
            ));
        }

        migrated += 1;
    }

    Ok((migrated, skipped))
}

#[tauri::command]
fn migrate_txt_notes_command(state: State<AppState>) -> Result<MigrationResult, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?;

    let (migrated, skipped) = migrate_txt_notes(&root)?;

    Ok(MigrationResult {
        migrated,
        skipped,
    })
}

#[tauri::command]
fn initialize_welcome_note(state: State<AppState>) -> Result<Option<String>, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();

    let settings_path = settings_file()?;

    let mut settings: serde_json::Value = match fs::read_to_string(&settings_path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("Could not parse application settings: {e}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({})
        }
        Err(error) => return Err(error.to_string()),
    };

    if settings
        .get("welcome_note_initialized")
        .and_then(|value| value.as_bool())
        == Some(true)
    {
        return Ok(None);
    }

    let settings_object = settings
        .as_object_mut()
        .ok_or("Application settings must be a JSON object")?;

    if contains_txt_notes(&root)? {
        settings_object.insert("welcome_note_initialized".into(), serde_json::json!(true));
        save_app_settings(&settings)?;
        return Ok(None);
    }

    let now = Local::now();
    let dir = root
        .join(format!("{}", now.year()))
        .join(now.format("%m-%B").to_string());

    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let date = now.format("%Y-%m-%d").to_string();
    let path = dir.join(format!("{date}.md"));

    let content = concat!(
        "# Welcome to Nohva!\n\n",
        "Notes. Ideas. New beginnings.\n\n",
        "A quiet space for your thoughts, ideas, reminders, and everything worth remembering.\n\n",
        "No accounts. No cloud dependency. No distractions. Just you and your notes, stored locally on your device.\n\n",
        "GETTING STARTED\n\n",
        "Create a new note and start writing. Your changes are saved automatically, and your notes are organised by date so you can easily find them later.\n\n",
        "Make space for your thoughts."
    );

    write_note_atomically(&path, content.as_bytes())?;
    remember_created_at(&root, &path)?;

    settings_object.insert("welcome_note_initialized".into(), serde_json::json!(true));

    save_app_settings(&settings)?;

    Ok(Some(path.to_string_lossy().into_owned()))
}

#[tauri::command]
fn list_notes(state: State<AppState>) -> Result<Vec<NoteSummary>, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    let mut output = Vec::new();
    let mut note_metadata = load_note_metadata(&root)?;
    let mut metadata_changed = false;

    fn walk(
        dir: &Path,
        root: &Path,
        out: &mut Vec<NoteSummary>,
        note_metadata: &mut serde_json::Map<String, serde_json::Value>,
        metadata_changed: &mut bool,
    ) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();

            if path.is_dir() {
                walk(&path, root, out, note_metadata, metadata_changed)?;
            } else if is_valid_note_filename(&path) {
                let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let date_part = name.get(..10).unwrap_or("");

                let content = fs::read_to_string(&path)
                    .map_err(|e| format!("Could not read {}: {}", path.display(), e))?;

                // Use filesystem birth/creation time, not modified time,
                // so editing a note never changes its sidebar creation time.
                let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;

                let key = portable_metadata_key(
                    root,
                    relative.to_str().ok_or("Invalid metadata path")?,
                )?;

                let created_at =
                    if let Some(value) = note_metadata.get(&key).and_then(|v| v.as_u64()) {
                        Some(value)
                    } else {
                        let value = fs::metadata(&path)
                            .ok()
                            .and_then(|metadata| metadata.created().ok())
                            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                            .map(|duration| duration.as_millis() as u64);

                        if let Some(value) = value {
                            note_metadata.insert(key, serde_json::json!(value));
                            *metadata_changed = true;
                        }

                        value
                    };

                out.push(NoteSummary {
                    date: date_part.to_string(),
                    path: path.to_string_lossy().into_owned(),
                    content,
                    created_at,
                });
            }
        }

        let _ = root;
        Ok(())
    }

    walk(
        &root,
        &root,
        &mut output,
        &mut note_metadata,
        &mut metadata_changed,
    )?;

    if metadata_changed {
        save_note_metadata(&root, &note_metadata)?;
    }

    output.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.path.cmp(&b.path)));

    Ok(output)
}

#[tauri::command]
fn read_note(path: String, state: State<AppState>) -> Result<NoteData, String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    let safe = safe_note_path(&root, &path)?;
    let content = fs::read_to_string(safe).map_err(|e| e.to_string())?;
    let mut lines = content.lines();
    let first = lines.next().unwrap_or("");
    if let Some(title) = first.strip_prefix("# ") {
        let mut body_lines = lines.collect::<Vec<_>>();
        if body_lines
            .first()
            .map(|line| line.is_empty())
            .unwrap_or(false)
        {
            body_lines.remove(0);
        }
        Ok(NoteData {
            title: title.to_string(),
            body: body_lines.join("\n"),
        })
    } else {
        Ok(NoteData {
            title: "".into(),
            body: content,
        })
    }
}

#[tauri::command]
fn save_note(
    path: String,
    title: String,
    body: String,
    state: State<AppState>,
) -> Result<(), String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    let safe = safe_note_path(&root, &path)?;
    let title = title.trim().replace('\n', " ").replace('\r', " ");
    let content = if title.is_empty() {
        body
    } else {
        format!("# {}\n\n{}", title, body)
    };
    write_note_atomically(&safe, content.as_bytes())
}

#[tauri::command]
fn rename_note(path: String, title: String, state: State<AppState>) -> Result<(), String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    let safe = safe_note_path(&root, &path)?;
    if !safe.is_file() {
        return Err("Note does not exist".into());
    }
    let title = title.trim().replace('\n', " ").replace('\r', " ");
    if title.is_empty() {
        return Err("A note title cannot be empty".into());
    }
    let existing = fs::read_to_string(&safe).map_err(|e| e.to_string())?;
    let body = if let Some(rest) = existing.strip_prefix("# ") {
        match rest.find('\n') {
            Some(index) => rest[index + 1..]
                .trim_start_matches(|c| c == '\r' || c == '\n')
                .to_string(),
            None => String::new(),
        }
    } else {
        existing
    };
    let content = format!("# {}\n\n{}", title, body);
    write_note_atomically(&safe, content.as_bytes())
}

#[tauri::command]
fn delete_note(path: String, state: State<AppState>) -> Result<(), String> {
    let root = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    let safe = safe_note_path(&root, &path)?;
    if !safe.is_file() {
        return Err("Note does not exist".into());
    }
    fs::remove_file(&safe).map_err(|e| e.to_string())?;
    let mut metadata = load_note_metadata(&root)?;

    let relative = safe.strip_prefix(&root).map_err(|e| e.to_string())?;
    let key = portable_metadata_key(&root, relative.to_str().ok_or("Invalid metadata path")?)?;

    metadata.remove(&key);

    save_note_metadata(&root, &metadata)
}

#[tauri::command]
fn reveal_notes_folder(state: State<AppState>) -> Result<(), String> {
    let path = state.notes_dir.lock().map_err(|e| e.to_string())?.clone();
    #[cfg(target_os = "linux")]
    let result = Command::new("xdg-open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let result = Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(path).spawn();
    result.map(|_| ()).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let notes_dir = default_notes_dir().expect("Could not initialize DailyNotes folder");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            notes_dir: Mutex::new(notes_dir),
        })
        .invoke_handler(tauri::generate_handler![
            get_notes_dir,
            set_notes_dir,
            has_legacy_txt_notes,
            migrate_txt_notes_command,
            create_today_note,
            initialize_welcome_note,
            list_notes,
            read_note,
            save_note,
            rename_note,
            delete_note,
            reveal_notes_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running DailyNotes");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn create_test_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let path = std::env::temp_dir().join(format!(
            "nohva-migration-test-{name}-{}-{unique}",
            std::process::id()
        ));

        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn migrates_txt_note_and_preserves_content_and_timestamp() {
        let root = create_test_dir("basic");
        let relative = PathBuf::from("2026/11-November/2026-11-25.txt");

        let txt_path = root.join(&relative);
        fs::create_dir_all(txt_path.parent().unwrap()).unwrap();

        let original = "# Existing Note\n\nThis is existing content.\n\nAnother paragraph.\n";
        fs::write(&txt_path, original).unwrap();

        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "2026/11-November/2026-11-25.txt".into(),
            serde_json::json!(123456789),
        );
        save_note_metadata(&root, &metadata).unwrap();

        let (migrated, skipped) = migrate_txt_notes(&root).unwrap();

        let md_path = txt_path.with_extension("md");

        assert_eq!(migrated, 1);
        assert_eq!(skipped, 0);
        assert!(!txt_path.exists());
        assert!(md_path.exists());
        assert_eq!(fs::read_to_string(&md_path).unwrap(), original);

        let updated_metadata = load_note_metadata(&root).unwrap();

        assert_eq!(
            updated_metadata
                .get("2026/11-November/2026-11-25.md")
                .and_then(|v| v.as_u64()),
            Some(123456789)
        );

        assert!(!updated_metadata.contains_key("2026/11-November/2026-11-25.txt"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skips_existing_markdown_without_overwriting_either_file() {
        let root = create_test_dir("collision");

        let txt_path = root.join("2026-11-25.txt");
        let md_path = root.join("2026-11-25.md");

        let txt_content = "Original text note";
        let md_content = "Existing Markdown note";

        fs::write(&txt_path, txt_content).unwrap();
        fs::write(&md_path, md_content).unwrap();

        let (migrated, skipped) = migrate_txt_notes(&root).unwrap();

        assert_eq!(migrated, 0);
        assert_eq!(skipped, 1);
        assert_eq!(fs::read_to_string(&txt_path).unwrap(), txt_content);
        assert_eq!(fs::read_to_string(&md_path).unwrap(), md_content);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migrates_notes_in_nested_directories() {
        let root = create_test_dir("nested");

        let txt_path = root
            .join("2026")
            .join("11-November")
            .join("2026-11-25-002.txt");

        fs::create_dir_all(txt_path.parent().unwrap()).unwrap();
        fs::write(&txt_path, "# Nested Note\n\nNested content").unwrap();

        let (migrated, skipped) = migrate_txt_notes(&root).unwrap();

        assert_eq!(migrated, 1);
        assert_eq!(skipped, 0);
        assert!(txt_path.with_extension("md").exists());
        assert!(!txt_path.exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migration_is_safe_to_run_again() {
        let root = create_test_dir("repeat");

        let txt_path = root.join("2026-11-25.txt");
        fs::write(&txt_path, "# Repeat Test\n\nContent").unwrap();

        let first = migrate_txt_notes(&root).unwrap();
        let second = migrate_txt_notes(&root).unwrap();

        assert_eq!(first, (1, 0));
        assert_eq!(second, (0, 0));

        assert!(!txt_path.exists());
        assert!(txt_path.with_extension("md").exists());

        fs::remove_dir_all(root).unwrap();
    }

}
