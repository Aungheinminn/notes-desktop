import { create } from "zustand";
import { api, DEFAULT_SETTINGS, type Folder, type Label, type Note, type Settings, type VaultStatus } from "./api";
import { setLang, t, type Lang } from "./i18n";
import { arrange, DEFAULT_FOLDER_ID, folderName, inView, type View } from "./lib/notes";
import { toast } from "./ui/overlay";

/** A new note's id until it has text. It is only stored then, so opening the editor and leaving adds nothing. */
export const DRAFT_ID = 0;

/** One stay in the editor. Its key outlives the draft getting a real id, so the editor isn't rebuilt mid-typing. */
export interface Session { key: number; noteId: number; body: string; doc: string | null; isNew: boolean }
export type SearchFilter = { t: "folder"; id: number } | { t: "color"; id: number } | { t: "labels" };

interface State {
  ready: boolean;
  error: string | null;
  folders: Folder[];
  labels: Label[];
  notes: Note[];
  /** Empty unless the Locked notes list is open. */
  lockedNotes: Note[];
  vault: VaultStatus;
  draft: Note | null;
  settings: Settings;
  lang: Lang;
  dark: boolean;
  view: View;
  color: number;
  session: Session | null;
  /** On a narrow window only one of the two shows. */
  pane: "list" | "note";
  sidebarOpen: boolean;
  searching: boolean;
  query: string;
  filter: SearchFilter | null;
}

const systemDark = matchMedia("(prefers-color-scheme: dark)");
const systemLang = (): Lang => (navigator.language.toLowerCase().startsWith("my") ? "my" : "en");
const derived = (settings: Settings) => ({
  lang: settings.language === "SYSTEM" ? systemLang() : settings.language === "BURMESE" ? "my" as const : "en" as const,
  dark: settings.theme === "SYSTEM" ? systemDark.matches : settings.theme === "DARK",
});

export const useStore = create<State>(() => ({
  ready: false, error: null, folders: [], labels: [], notes: [], lockedNotes: [], vault: { exists: false, hasPin: false, triesLeft: 5, hasDeviceCopy: false }, draft: null, settings: DEFAULT_SETTINGS, ...derived(DEFAULT_SETTINGS),
  view: { t: "list" }, color: 0, session: null, pane: "list", sidebarOpen: false, searching: false, query: "", filter: null,
}));
const get = useStore.getState;
const set = useStore.setState;
systemDark.addEventListener("change", () => set(derived(get().settings)));

const isNarrow = () => innerWidth < 640;

export const allNotes = (s: Pick<State, "notes" | "lockedNotes" | "draft">): Note[] => [...(s.draft ? [s.draft] : []), ...s.lockedNotes, ...s.notes];
export const openedNote = (s: State): Note | null => (s.session && allNotes(s).find((n) => n.id === s.session!.noteId)) || null;
/** What the list shows, top to bottom. */
export const listed = (s: State): Note[] => {
  const color = s.settings.noteColors && (s.view.t === "list" || s.view.t === "locked") ? s.color : 0;
  return inView(allNotes(s), s.view).filter((n) => !color || n.color === color);
};

/* ---------- saving ---------- */

const SAVE_DELAY_MS = 300;
type Content = { body: string; doc: string | null };

/** Every write waits for the one before it, so a slow save can never land on top of a newer one. */
let queue: Promise<unknown> = Promise.resolve();
function enqueue<T>(work: () => Promise<T>): Promise<T> {
  const run = queue.then(work);
  queue = run.catch(() => {});
  return run;
}

let pending: { key: number; read: () => Content } | null = null;
let timer = 0;

export function contentChanged(key: number, read: () => Content) {
  pending = { key, read };
  clearTimeout(timer);
  timer = window.setTimeout(() => void flush(), SAVE_DELAY_MS);
}

/** Saves what was typed. False when it couldn't, and then the text stays queued for the next try. */
export function flush(): Promise<boolean> {
  clearTimeout(timer);
  const work = pending;
  pending = null;
  if (!work) return enqueue(async () => true);
  const content = work.read();
  return enqueue(async () => {
    try {
      await save(work.key, content);
      return true;
    } catch (e) {
      console.error(e);
      pending ??= { key: work.key, read: () => content };
      toast(t("save_failed"), t("retry"), () => void flush());
      return false;
    }
  });
}

/** The note each stay in the editor writes to; it outlives the stay, so a last save still knows where to go. */
const noteOf = new Map<number, number>();

async function save(key: number, { body, doc }: Content) {
  const { draft } = get();
  const id = noteOf.get(key) ?? DRAFT_ID;
  if (id !== DRAFT_ID) {
    const saved = await api.saveNote(id, body, doc);
    const swap = (list: Note[]) => list.map((n) => (n.id === saved?.id ? saved : n));
    if (saved) set((s) => (saved.locked ? { lockedNotes: swap(s.lockedNotes) } : { notes: swap(s.notes) }));
    return;
  }
  if (!draft || !body.trim()) return;
  const saved = await api.createNote({ ...draft, body, doc });
  if (!saved) return;
  noteOf.set(key, saved.id);
  set((s) => ({ ...(saved.locked ? { lockedNotes: [saved, ...s.lockedNotes] } : { notes: [saved, ...s.notes] }), draft: null, session: s.session?.key === key ? { ...s.session, noteId: saved.id } : s.session }));
}

/** Finishes with the open note: saves it, or drops it when it was left empty. */
async function leave(): Promise<boolean> {
  if (!(await flush())) return false;
  const note = openedNote(get());
  if (note && note.deletedAt === null && !note.body.trim()) {
    if (note.id !== DRAFT_ID) await enqueue(() => api.discardNote(note.id));
    set((s) => ({ draft: null, notes: s.notes.filter((n) => n.id !== note.id), lockedNotes: s.lockedNotes.filter((n) => n.id !== note.id) }));
  }
  return true;
}
export const beforeClose = leave;

/* ---------- loading and changing ---------- */

async function refresh() {
  const { folders, labels, notes, settings } = await enqueue(api.snapshot);
  const vault = await enqueue(api.vaultStatus);
  const lockedNotes = get().view.t === "locked" ? await enqueue(api.lockedNotes) : [];
  applySettings({ ...DEFAULT_SETTINGS, ...settings });
  set({ folders, labels, notes, vault, lockedNotes, ready: true });
}

function applySettings(settings: Settings) {
  const next = derived(settings);
  setLang(next.lang);
  set({ settings, ...next });
}

/** Typing goes in first, so a change never works on an older copy of the note. */
async function change(work: () => Promise<unknown>) {
  if (!(await flush())) return false;
  try {
    await enqueue(work);
    await refresh();
    return true;
  } catch (e) {
    console.error(e);
    toast(t("action_failed"));
    return false;
  }
}

const PURGE_EVERY_MS = 3_600_000;

export async function start() {
  try {
    await refresh();
    await openFirst();
  } catch (e) {
    set({ error: String(e) });
    return;
  }
  setInterval(() => void change(async () => { await api.purgeExpired(); }), PURGE_EVERY_MS);
}

export async function setSetting<K extends keyof Settings>(key: K, value: Settings[K]) {
  applySettings({ ...get().settings, [key]: value });
  if (key === "noteColors") set({ color: 0 });
  await enqueue(() => api.setSetting(key, value)).catch((e) => { console.error(e); toast(t("action_failed")); });
}

/* ---------- moving around ---------- */

let sessionKey = 0;

export async function openNote(id: number) {
  const { session } = get();
  if (session?.noteId === id) return set({ pane: "note" });
  if (!(await leave())) return;
  const key = ++sessionKey;
  const note = await enqueue(() => api.getNote(id));
  // Another note may have been picked while this one was being read.
  if (!note || key !== sessionKey) return;
  noteOf.set(key, id);
  set({ session: { key, noteId: id, body: note.body, doc: note.doc, isNew: false }, pane: "note" });
}

async function openFirst() {
  const s = get();
  const notes = listed(s);
  const first = s.view.t === "deleted" ? notes[0] : arrange(notes, s.settings)[0]?.notes[0];
  if (first && !isNarrow()) await openNote(first.id);
  set({ pane: "list" });
}

export async function go(view: View, color = 0) {
  if (!(await leave())) return;
  sessionKey++;
  await leaveLocked(view);
  set({ view, color, session: null, pane: "list", sidebarOpen: false, searching: false });
  if (view.t !== "settings") await openFirst();
}

/** The keys stay in memory only while the Locked notes list is showing. */
async function leaveLocked(next: View) {
  if (get().view.t !== "locked" || next.t === "locked") return;
  set({ lockedNotes: [], session: null });
  await enqueue(api.closeVault);
}

export const setColorFilter = (color: number) => set({ color });

export async function newNote() {
  if (!(await leave())) return;
  const current = get().view;
  const locked = current.t === "locked";
  const view: View = current.t === "list" || locked ? current : { t: "list" };
  const { folder, label } = view.t === "list" ? view : {} as { folder?: number; label?: number };
  const now = Date.now();
  const draft: Note = {
    id: DRAFT_ID, folderId: folder ?? DEFAULT_FOLDER_ID, body: "", doc: null, createdAt: now, updatedAt: now,
    pinned: false, deletedAt: null, color: 0, priority: false, locked, labels: label ? [label] : [],
  };
  set({ view, color: 0, draft, session: { key: ++sessionKey, noteId: DRAFT_ID, body: "", doc: null, isNew: true }, pane: "note", sidebarOpen: false, searching: false });
}

/** From search: stays in the current list when the note is there, and goes to All Notes when it isn't. */
export async function openFromSearch(id: number) {
  set({ searching: false });
  if (!listed(get()).some((n) => n.id === id)) {
    if (!(await leave())) return;
    await leaveLocked({ t: "list" });
    set({ view: { t: "list" }, color: 0, session: null });
  }
  if (get().notes.find((n) => n.id === id)?.pinned) await setSetting("pinnedCollapsed", false);
  await openNote(id);
}

export async function backToList() {
  if (await leave()) set({ session: null, pane: "list" });
}

export function openSearch() {
  const { filter, folders } = get();
  const gone = filter?.t === "folder" && !folders.some((f) => f.id === filter.id);
  set({ searching: true, sidebarOpen: false, filter: gone ? null : filter });
}

/* ---------- notes ---------- */

const editDraft = (patch: Partial<Note>) => set((s) => (s.draft ? { draft: { ...s.draft, ...patch } } : {}));

/** A draft has no row yet, so its changes wait with it. It may get one while typing is flushed. */
async function changeNote(id: number, patch: Partial<Note>, work: (id: number) => Promise<void>) {
  if (id === DRAFT_ID) {
    await flush();
    if (get().draft) return editDraft(patch);
    id = get().session?.noteId ?? DRAFT_ID;
  }
  await change(() => work(id));
}

export async function setPinned(note: Note, pinned: boolean) {
  if (pinned) await setSetting("pinnedCollapsed", false);
  await changeNote(note.id, { pinned }, (id) => api.setPinned(id, pinned));
}
export const setNoteColor = (note: Note, color: number) => changeNote(note.id, { color }, (id) => api.setColor(id, color));
export const moveNote = (note: Note, folderId: number) => changeNote(note.id, { folderId }, (id) => api.moveNote(id, folderId));
export const setNoteLabel = (note: Note, labelId: number, on: boolean) =>
  changeNote(note.id, { labels: on ? [...note.labels, labelId] : note.labels.filter((l) => l !== labelId) }, (id) => api.setLabel(id, labelId, on));

export async function deleteNote(note: Note) {
  const open = get().session?.noteId === note.id;
  const row = await settle(note);
  if (row) await change(() => api.deleteNote(row.id));
  if (open) await openFirst();
}

async function afterDeleted(id: number | null) {
  if (id !== null && get().session?.noteId !== id) return;
  sessionKey++;
  set({ session: null });
  if (inView(get().notes, { t: "deleted" }).length) await openFirst();
  else await go({ t: "list" });
}
export async function restoreNote(id: number) {
  if (await change(() => api.restoreNote(id))) await afterDeleted(id);
}
export async function deleteForever(id: number) {
  if (await change(() => api.deleteForever(id))) await afterDeleted(id);
}
export async function emptyDeleted() {
  if (await change(api.emptyDeleted)) await afterDeleted(null);
}

/* ---------- locked notes ---------- */

/** Call once the vault is open, or when nothing has ever been locked. */
export async function showLocked() {
  if (!(await leave())) return;
  sessionKey++;
  try {
    const lockedNotes = await enqueue(api.lockedNotes);
    set({ view: { t: "locked" }, lockedNotes, color: 0, session: null, pane: "list", sidebarOpen: false, searching: false });
  } catch (e) {
    console.error(e);
    toast(t("action_failed"));
  }
}

/** Hides locked notes again, such as when the window is minimized or left alone. */
export async function relock() {
  if (get().view.t === "locked") await go({ t: "list" });
}

/** Closes the open note first, so what is locked is what was typed. Returns its row, or null when there is none. */
async function settle(note: Note): Promise<Note | null> {
  if (get().session?.noteId === note.id) {
    if (!(await flush())) return null;
    note = openedNote(get()) ?? note;
    await leave();
    sessionKey++;
    set({ session: null });
  }
  return allNotes(get()).find((n) => n.id === note.id) ?? null;
}

/** Needs a PIN to exist, but not to be typed. */
export async function lockNote(note: Note) {
  const open = get().session?.noteId === note.id;
  const row = await settle(note);
  if (!row) return;
  let before: Note | null = null;
  if (!(await change(async () => { before = await api.lockNote(row.id); }))) return;
  if (open) await openFirst();
  const was = before as Note | null;
  toast(t("note_locked_hidden"), t("undo"), () => { if (was) void change(() => api.undoLock(was.id, was.body, was.doc)); });
}

export async function unlockNote(note: Note) {
  const open = get().session?.noteId === note.id;
  const row = await settle(note);
  if (!row || !(await change(() => api.unlockNote(row.id)))) return;
  if (open) await openFirst();
  toast(t("note_unlocked", nameOfFolder(row.folderId)), t("undo"), () => void change(() => api.lockNote(row.id)));
}

export async function refreshVault(): Promise<VaultStatus> {
  const vault = await enqueue(api.vaultStatus);
  set({ vault });
  return vault;
}

/** After a PIN was checked for anything but opening the list. */
export async function closeVault() {
  if (get().view.t !== "locked") await enqueue(api.closeVault);
}

/* ---------- folders and labels ---------- */

export const createFolder = (name: string) => change(() => api.createFolder(name));
export const renameFolder = (id: number, name: string) => change(() => api.renameFolder(id, name));
export async function deleteFolder(id: number) {
  const { view, session } = get();
  const showing = view.t === "list" && view.folder === id;
  const open = openedNote(get());
  if (open?.folderId === id) {
    if (!(await leave())) return;
    sessionKey++;
    set({ session: null });
  }
  await change(() => api.deleteFolder(id));
  if (showing) await go({ t: "list" });
  else if (session && !get().session) await openFirst();
}

export async function createLabel(name: string): Promise<number | null> {
  let id: number | null = null;
  await setSetting("labelsOpen", true);
  await change(async () => { id = await api.createLabel(name); });
  return id;
}
export const renameLabel = (id: number, name: string) => change(() => api.renameLabel(id, name));
export async function deleteLabel(id: number) {
  const { view } = get();
  set((s) => (s.draft ? { draft: { ...s.draft, labels: s.draft.labels.filter((l) => l !== id) } } : {}));
  await change(() => api.deleteLabel(id));
  if (view.t === "list" && view.label === id) await go({ t: "list" });
}

export const labelProblem = (except?: number) => (name: string) =>
  get().labels.some((l) => l.id !== except && l.name.toLowerCase() === name.toLowerCase()) ? t("label_exists", name) : null;

export const nameOfFolder = (id: number) => {
  const folder = get().folders.find((f) => f.id === id);
  return folder ? folderName(folder) : "";
};
