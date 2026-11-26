import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { open as chooseFolder } from "@tauri-apps/plugin-dialog";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { Markdown } from "@tiptap/markdown";
import { TableKit } from "@tiptap/extension-table";

let editor;
let suppressEditorUpdates = false;

const $ = (id) => document.getElementById(id);
const state = {
  notes: [],
  activePath: null,
  root: "",
  timer: null,
  dirty: false,
  revision: 0,
  savePromise: null,
  expandedDates: new Set([currentIso()]),
  collapsedDates: new Set(),
  theme: localStorage.getItem("dailynotes-theme") || "light",
};
const dateFmt = new Intl.DateTimeFormat(undefined, {
  weekday: "long",
  year: "numeric",
  month: "long",
  day: "numeric",
});
const shortFmt = new Intl.DateTimeFormat(undefined, {
  day: "numeric",
  month: "short",
  year: "numeric",
});
const timeFmt = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});
let toastTimer;
function toast(message) {
  const el = $("toast");
  el.textContent = message;
  el.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("show"), 2200);
}
function setSaveState(value) {
  $("save-state").textContent = value;
}
function formatDate(iso) {
  const [y, m, d] = iso.split("-").map(Number);
  return new Date(y, m - 1, d, 12);
}
function currentIso() {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}
function titleFromContent(content) {
  const line = content.split(/\r?\n/).find((x) => x.trim());
  return line?.replace(/^#\s*/, "").trim() || "Untitled note";
}
function preview(content) {
  const lines = content
    .split(/\r?\n/)
    .map((x) => x.trim())
    .filter(Boolean);
  if (!lines.length) return "Empty note";
  return lines[0].replace(/^#\s*/, "") || "Untitled note";
}
function createdTime(note) {
  return Number.isFinite(note.created_at)
    ? timeFmt.format(new Date(note.created_at))
    : "Time unavailable";
}
function renderList() {
  const q = $("search").value.trim().toLowerCase();
  const list = state.notes.filter(
    (n) =>
      !q ||
      n.date.includes(q) ||
      shortFmt.format(formatDate(n.date)).toLowerCase().includes(q) ||
      n.content.toLowerCase().includes(q),
  );
  const groups = new Map();
  for (const note of list) {
    if (!groups.has(note.date)) groups.set(note.date, []);
    groups.get(note.date).push(note);
  }
  const container = $("notes-list");
  container.innerHTML = "";
  if (!list.length) {
    container.innerHTML = `<div class="empty-list">${q ? "No matching notes." : "Your notes will appear here. Create one to get started."}</div>`;
    return;
  }
  for (const [date, notes] of groups) {
    const expanded =
      !state.collapsedDates.has(date) &&
      (q.length > 0 || state.expandedDates.has(date));
    const group = document.createElement("section");
    group.className = "date-group";
    const heading = document.createElement("button");
    heading.type = "button";
    heading.className = "date-group-heading";
    heading.setAttribute("aria-expanded", String(expanded));
    heading.innerHTML =
      '<span class="date-group-chevron" aria-hidden="true">▸</span><span class="date-group-label"></span><span class="date-group-count"></span>';
    heading.querySelector(".date-group-label").textContent = shortFmt.format(
      formatDate(date),
    );
    heading.querySelector(".date-group-count").textContent = String(
      notes.length,
    );
    heading.addEventListener("click", () => {
      if (expanded) {
        state.expandedDates.delete(date);
        state.collapsedDates.add(date);
      } else {
        state.expandedDates.add(date);
        state.collapsedDates.delete(date);
      }
      renderList();
    });
    group.appendChild(heading);
    if (expanded) {
      const items = document.createElement("div");
      items.className = "date-group-items";
      for (const note of notes) {
        const row = document.createElement("div");
        row.className =
          "note-row" + (note.path === state.activePath ? " active" : "");
        const b = document.createElement("button");
        b.type = "button";
        b.className = "note-item";
        b.innerHTML =
          '<span class="note-preview"></span><span class="note-subtitle"></span>';
        b.querySelector(".note-preview").textContent = preview(note.content);
        b.querySelector(".note-subtitle").textContent = createdTime(note);
        b.addEventListener("click", () => {
          state.expandedDates.add(date);
          state.collapsedDates.delete(date);
          openNote(note.path);
        });
        const actions = document.createElement("div");
        actions.className = "note-actions";
        const rename = document.createElement("button");
        rename.type = "button";
        rename.className = "note-action";
        rename.title = "Rename note";
        rename.setAttribute("aria-label", "Rename note");
        rename.textContent = "✎";
        rename.addEventListener("click", (e) => {
          e.stopPropagation();
          showRenameDialog(note);
        });
        const del = document.createElement("button");
        del.type = "button";
        del.className = "note-action delete-action";
        del.title = "Delete note";
        del.setAttribute("aria-label", "Delete note");
        del.textContent = "×";
        del.addEventListener("click", (e) => {
          e.stopPropagation();
          showDeleteDialog(note);
        });
        actions.append(rename, del);
        row.append(b, actions);
        items.appendChild(row);
      }
      group.appendChild(items);
    }
    container.appendChild(group);
  }
}

function plainTextToHtml(text) {
  const escapeHtml = (value) =>
    value
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");

  return text
    .split(/\n/)
    .map((line) => `<p>${escapeHtml(line) || "<br>"}</p>`)
    .join("");
}

function updateWordCount() {
  const text = editor ? editor.getText().trim() : "";
  const words = text ? text.split(/\s+/).length : 0;

  $("word-count").textContent = `${words} ${words === 1 ? "word" : "words"}`;
}

function setEditorContent(body, path) {
  suppressEditorUpdates = true;

  try {
    if (path?.toLowerCase().endsWith(".md")) {
      editor.commands.setContent(body, {
        contentType: "markdown",
      });
    } else {
      editor.commands.setContent(plainTextToHtml(body), {
        contentType: "html",
      });
    }

    // Preserve the loaded document, but discard the previous editor's history.
    const documentContent = editor.getJSON();

    createEditor(documentContent);
  } finally {
    suppressEditorUpdates = false;
  }

  updateWordCount();
}

function getEditorBody() {
  if (!state.activePath) return "";

  if (state.activePath.toLowerCase().endsWith(".md")) {
    return editor.getMarkdown();
  }

  return editor.getText();
}

function updateToolbarState() {
  if (!editor) return;

  const selection = editor.state.selection;
  const $from = selection.$from;

  let tableNode = null;
  let selectedRowIndex = -1;

  // Find the table containing the current selection
  for (let depth = $from.depth; depth > 0; depth--) {
    const node = $from.node(depth);

    if (node.type.name === "table") {
      tableNode = node;
      selectedRowIndex = $from.index(depth);
      break;
    }
  }

  const isInsideTable = !!tableNode;
  const tableHasMultipleRows = tableNode && tableNode.childCount > 1;
  const isHeaderRowSelected = isInsideTable && selectedRowIndex === 0;

  const tableColumnCount =
    tableNode && tableNode.firstChild ? tableNode.firstChild.childCount : 0;

  const tableHasMultipleColumns = tableColumnCount > 1;

  document.querySelectorAll(".format-button").forEach((button) => {
    const command = button.dataset.command;

    let active = false;

    if (command === "bold") {
      active = editor.isActive("bold");
    } else if (command === "italic") {
      active = editor.isActive("italic");
    } else if (command === "underline") {
      active = editor.isActive("underline");
    }

    button.classList.toggle("is-active", active);

    if (command === "undo") {
      button.disabled = !editor.can().undo();
    } else if (command === "redo") {
      button.disabled = !editor.can().redo();
    } else if (command === "add-row") {
      button.disabled = !isInsideTable;
    } else if (command === "remove-row") {
      button.disabled =
        !isInsideTable || !tableHasMultipleRows || isHeaderRowSelected;
    } else if (command === "add-column") {
      button.disabled = !isInsideTable;
    } else if (command === "remove-column") {
      button.disabled = !isInsideTable || !tableHasMultipleColumns;
    }
  });
}

function createEditor(content = "") {
  if (editor) {
    editor.destroy();
  }

  editor = new Editor({
    element: $("editor"),

    extensions: [
      StarterKit,
      Markdown,
      TableKit.configure({
        table: {
          resizable: false,
        },
      }),
    ],

    content,

    onUpdate() {
      if (!suppressEditorUpdates) {
        scheduleSave();
      }

      updateToolbarState();
    },

    onSelectionUpdate() {
      updateToolbarState();
    },
  });

  updateToolbarState();
}

function initializeEditor() {
  createEditor("");

  document.querySelectorAll(".format-button").forEach((button) => {
    // Preserve text selection when clicking toolbar buttons.
    button.addEventListener("mousedown", (event) => {
      event.preventDefault();
    });

    button.addEventListener("click", () => {
      const command = button.dataset.command;

      switch (command) {
        case "bold":
          editor.chain().focus().toggleBold().run();
          break;

        case "italic":
          editor.chain().focus().toggleItalic().run();
          break;

        case "underline":
          editor.chain().focus().toggleUnderline().run();
          break;

        case "undo":
          editor.chain().focus().undo().run();
          break;

        case "redo":
          editor.chain().focus().redo().run();
          break;

        case "add-row":
          editor.chain().focus().addRowAfter().run();
          break;

        case "remove-row":
          editor.chain().focus().deleteRow().run();
          break;

        case "add-column":
          editor.chain().focus().addColumnAfter().run();
          break;

        case "remove-column":
          editor.chain().focus().deleteColumn().run();
          break;

        case "insert-table":
          $("table-dialog").showModal();
          $("table-rows").focus();
          break;
      }

      updateToolbarState();
    });
  });
}

$("table-cancel").addEventListener("click", () => {
  $("table-dialog").close();
});

$("table-insert").addEventListener("click", () => {
  const rows = Number($("table-rows").value);
  const columns = Number($("table-columns").value);

  if (
    !Number.isInteger(rows) ||
    !Number.isInteger(columns) ||
    rows < 1 ||
    rows > 20 ||
    columns < 1 ||
    columns > 10
  ) {
    toast("Choose between 1–20 rows and 1–10 columns");
    return;
  }

  $("table-dialog").close();

  editor
    .chain()
    .focus()
    .insertTable({
      rows,
      cols: columns,
      withHeaderRow: true,
    })
    .run();
});

function updateEditorMeta() {
  const date = state.activePath?.match(
    /(\d{4}-\d{2}-\d{2})(?:-\d+)?\.(?:txt|md)$/,
  )?.[1];
  $("date-label").textContent = date
    ? dateFmt.format(formatDate(date))
    : "Create a note";
  $("file-label").textContent = state.activePath
    ? state.activePath.split(/[\\/]/).slice(-1)[0]
    : "No note selected";
  $("breadcrumb").innerHTML =
    "Notes <span>/</span> " +
    (date ? shortFmt.format(formatDate(date)) : "New note");
}
async function refreshNotes() {
  state.notes = await invoke("list_notes");
  state.notes.sort(
    (a, b) =>
      b.date.localeCompare(a.date) || (b.created_at ?? 0) - (a.created_at ?? 0),
  );
  renderList();
}
async function flushPendingSave() {
  clearTimeout(state.timer);
  if (state.dirty) await saveNote();
  if (state.savePromise) await state.savePromise;
}
async function openNote(path) {
  if (path === state.activePath) return;
  await flushPendingSave();
  const note = await invoke("read_note", { path });
  state.activePath = path;
  try {
    localStorage.setItem("nohva-last-note", path);
  } catch (_) {}
  const selectedDate = path.match(
    /(\d{4}-\d{2}-\d{2})(?:-\d+)?\.(?:txt|md)$/,
  )?.[1];
  if (selectedDate) state.expandedDates.add(selectedDate);
  $("note-title").value = note.title;
  setEditorContent(note.body, path);
  state.dirty = false;
  setSaveState("All changes saved");
  updateWordCount();
  updateEditorMeta();
  renderList();
}
async function createToday() {
  try {
    await flushPendingSave();
    const path = await invoke("create_today_note");
    state.expandedDates.add(currentIso());
    state.collapsedDates.delete(currentIso());
    await refreshNotes();
    await openNote(path);
    $("note-title").focus();
  } catch (e) {
    toast(`Could not create note: ${e}`);
  }
}

async function saveNote() {
  if (!state.activePath || !state.dirty) return;

  clearTimeout(state.timer);

  // If a save is already running, wait for it to finish.
  // Then save again if newer edits are waiting.
  if (state.savePromise) {
    await state.savePromise;

    if (state.dirty) {
      return saveNote();
    }

    return;
  }

  const path = state.activePath;
  const title = $("note-title").value;
  const body = getEditorBody();
  const revision = state.revision;

  state.dirty = false;
  setSaveState("Saving…");

  const task = (async () => {
    try {
      await invoke("save_note", { path, title, body });

      if (state.activePath === path && state.revision === revision) {
        state.dirty = false;
        setSaveState("All changes saved");
      }

      await refreshNotes();
    } catch (e) {
      if (state.activePath === path) {
        state.dirty = true;
      }

      setSaveState("Save failed");
      toast(String(e));
      throw e;
    }
  })();

  state.savePromise = task;

  try {
    await task;
  } finally {
    if (state.savePromise === task) {
      state.savePromise = null;
    }
  }

  // If the user edited while the save was running,
  // schedule another save for the latest revision.
  if (state.dirty && state.activePath === path) {
    clearTimeout(state.timer);
    state.timer = setTimeout(() => saveNote().catch(() => {}), 150);
  }
}
function scheduleSave() {
  state.revision++;
  state.dirty = true;
  setSaveState("Unsaved changes");
  clearTimeout(state.timer);
  state.timer = setTimeout(() => saveNote().catch(() => {}), 3000);
  updateWordCount();
}
let dialogTarget = null;
function closeNoteDialog() {
  $("note-dialog").close();
  dialogTarget = null;
}
function showRenameDialog(note) {
  dialogTarget = note;
  $("dialog-title").textContent = "Rename note";
  $("dialog-message").textContent =
    "Choose a new title for this note. Its filename will remain unchanged.";
  $("rename-input").hidden = false;
  $("rename-input").value = titleFromContent(note.content);
  $("dialog-cancel").textContent = "Cancel";
  $("dialog-confirm").textContent = "Save title";
  $("note-dialog").dataset.action = "rename";
  $("note-dialog").showModal();
  $("rename-input").focus();
  $("rename-input").select();
}
function showDeleteDialog(note) {
  dialogTarget = note;
  $("dialog-title").textContent = "Delete note?";
  $("dialog-message").textContent =
    `“${titleFromContent(note.content)}” will be permanently deleted from your notes folder. This cannot be undone.`;
  $("rename-input").hidden = true;
  $("dialog-cancel").textContent = "Keep note";
  $("dialog-confirm").textContent = "Delete permanently";
  $("note-dialog").dataset.action = "delete";
  $("note-dialog").showModal();
}
async function confirmNoteDialog() {
  const note = dialogTarget;
  if (!note) return;
  const action = $("note-dialog").dataset.action;
  try {
    if (action === "rename") {
      const title = $("rename-input").value.trim();
      if (!title) {
        toast("Please enter a title");
        return;
      }
      await flushPendingSave();
      await invoke("rename_note", { path: note.path, title });
      if (state.activePath === note.path) $("note-title").value = title;
      await refreshNotes();
      toast("Note renamed");
    } else if (action === "delete") {
      await flushPendingSave();
      await invoke("delete_note", { path: note.path });
      const wasActive = state.activePath === note.path;
      if (wasActive) {
        state.activePath = null;
        $("note-title").value = "";
        setEditorContent("", null);
        state.dirty = false;
        updateWordCount();
        updateEditorMeta();
      }
      await refreshNotes();
      if (wasActive && state.notes.length) await openNote(state.notes[0].path);
      else if (wasActive) {
        setSaveState("All changes saved");
      }
      toast("Note deleted");
    }
    closeNoteDialog();
  } catch (e) {
    toast(`Could not ${action === "rename" ? "rename" : "delete"} note: ${e}`);
  }
}
$("dialog-cancel").addEventListener("click", closeNoteDialog);
$("dialog-confirm").addEventListener("click", confirmNoteDialog);
$("note-dialog").addEventListener("click", (e) => {
  if (e.target === $("note-dialog")) closeNoteDialog();
});
$("rename-input").addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    confirmNoteDialog();
  }
});
async function selectNotesFolder() {
  await flushPendingSave();

  const selected = await chooseFolder({
    directory: true,
    multiple: false,
    title: "Choose your DailyNotes folder",
  });
  if (!selected) return;
  await invoke("set_notes_dir", { path: selected });
  state.root = selected;
  state.activePath = null;
  $("note-title").value = "";
  setEditorContent("", null);
  state.dirty = false;
  updateEditorMeta();
  await refreshNotes();
  toast("Notes folder changed");
}
function applyTheme() {
  document.body.classList.toggle("dark", state.theme === "dark");
  localStorage.setItem("dailynotes-theme", state.theme);
}
$("about-button").addEventListener("click", () =>
  $("about-dialog").showModal(),
);
$("about-close").addEventListener("click", () => $("about-dialog").close());
$("about-dialog").addEventListener("click", (e) => {
  if (e.target === $("about-dialog")) $("about-dialog").close();
});
$("new-note").addEventListener("click", createToday);
$("today-link").addEventListener("click", async () => {
  const today = state.notes.find((n) => n.date === currentIso());
  if (today) await openNote(today.path);
  else await createToday();
});
$("search").addEventListener("input", renderList);

$("note-title").addEventListener("input", scheduleSave);
$("folder-button").addEventListener("click", selectNotesFolder);
$("theme-button").addEventListener("click", () => {
  state.theme = state.theme === "dark" ? "light" : "dark";
  applyTheme();
});
$("open-folder").addEventListener("click", async () => {
  await invoke("reveal_notes_folder");
});
document.addEventListener("keydown", async (e) => {
  const mod = e.ctrlKey || e.metaKey;
  if (!mod || e.altKey || $("note-dialog").open) return;
  const key = e.key.toLowerCase();
  if (key === "s") {
    e.preventDefault();
    try {
      await flushPendingSave();
      toast("Note saved");
    } catch (_) {
      // saveNote already reports the failure in the status line and toast.
    }
  } else if (key === "n") {
    e.preventDefault();
    if (!e.repeat) await createToday();
  } else if (key === "f") {
    e.preventDefault();
    $("search").focus();
    $("search").select();
  }
});

async function init() {
  applyTheme();

  try {
    state.root = await invoke("get_notes_dir");
    await handleLegacyNoteMigration();
    const welcomePath = await invoke("initialize_welcome_note");

    await refreshNotes();

    if (welcomePath) {
      await openNote(welcomePath);
      return;
    }

    let lastPath = null;

    try {
      lastPath = localStorage.getItem("nohva-last-note");
    } catch (_) {}

    const lastNote = lastPath
      ? state.notes.find((n) => n.path === lastPath)
      : null;

    const today = state.notes.find((n) => n.date === currentIso());

    if (lastNote) {
      await openNote(lastNote.path);
    } else if (today) {
      await openNote(today.path);
    } else {
      await createToday();
    }
  } catch (e) {
    toast(`Could not start: ${e}`);
    setSaveState("Storage unavailable");
  }
}

// async function handleLegacyNoteMigration() {
//   const hasLegacyNotes = await invoke("has_legacy_txt_notes");

//   if (!hasLegacyNotes) return;
async function handleLegacyNoteMigration() {
  const hasLegacyNotes = await invoke("has_legacy_txt_notes");

  if (!hasLegacyNotes) {
    return;
  }

  const dialog = $("migration-dialog");
  const laterButton = $("migration-later");
  const confirmButton = $("migration-confirm");

  return new Promise((resolve) => {
    const closeDialog = (result) => {
      dialog.close();
      resolve(result);
    };

    laterButton.onclick = () => closeDialog(false);

    confirmButton.onclick = async () => {
      confirmButton.disabled = true;
      confirmButton.textContent = "Migrating...";

      try {
        const result = await invoke("migrate_txt_notes_command");

        const migrated = result.migrated;
        const skipped = result.skipped;
        closeDialog(true);

        if (skipped > 0) {
          toast(`Migrated ${migrated} notes. Skipped ${skipped} conflicts.`);
        } else {
          toast(`Successfully migrated ${migrated} notes to Markdown.`);
        }
      } catch (error) {
        toast(`Migration failed: ${error}`);
        closeDialog(false);
      } finally {
        confirmButton.disabled = false;
        confirmButton.textContent = "Migrate notes";
      }
    };

    dialog.oncancel = () => resolve(false);

    dialog.showModal();
  });
}

initializeEditor();
init();
