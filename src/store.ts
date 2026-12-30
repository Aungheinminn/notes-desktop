import { create } from "zustand";
import { api, DEFAULT_SETTINGS, type Account, type DriveStatus, type Folder, type Label, type Note, type Settings, type SignInResult, type VaultStatus } from "./api";
import { setLang, t, tn, type Lang } from "./i18n";
import { nameInKashy, namesSettled, paymentCount, readKashy } from "./kashy";
import { arrange, DEFAULT_FOLDER_ID, folderName, inView, noteTitle, type View } from "./lib/notes";
import { toast } from "./ui/overlay";

/** A new note's id until it has text. It is only stored then, so opening the editor and leaving adds nothing. */
export const DRAFT_ID = 0;

/** One stay in the editor. Its key outlives the draft getting a real id, so the editor isn't rebuilt mid-typing. */
export interface Session { key: number; noteId: number; body: string; doc: string | null; isNew: boolean }
export type SearchFilter = { t: "folder"; id: number } | { t: "color"; id: number } | { t: "labels" };

/** Which Drive row is at work, or waiting for the browser. */
export type DriveBusy = { row: "all" | "locked"; browser: boolean } | null;
export type SyncStatus = "idle" | "syncing" | "synced" | "failed";

interface State {
  ready: boolean;
  error: string | null;
  folders: Folder[];
  labels: Label[];
  notes: Note[];
  /** Empty unless the Locked notes list is open. */
  lockedNotes: Note[];
  vault: VaultStatus;
  account: Account;
  sync: SyncStatus;
  /** Read when Settings opens and after each backup; null until then. */
  drive: DriveStatus | null;
  driveBusy: DriveBusy;
  /** The version of a newer Notenest, once one is out. */
  update: string | null;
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
  /** Find in the open note. `focus` moves on each time the bar is asked for, so it takes the keyboard again. */
  find: { noteId: number; query: string; focus: number } | null;
}

const systemDark = matchMedia("(prefers-color-scheme: dark)");
const systemLang = (): Lang => (navigator.language.toLowerCase().startsWith("my") ? "my" : "en");
const derived = (settings: Settings) => ({
  lang: settings.language === "SYSTEM" ? systemLang() : settings.language === "BURMESE" ? "my" as const : "en" as const,
  dark: settings.theme === "SYSTEM" ? systemDark.matches : settings.theme === "DARK",
});

export const useStore = create<State>(() => ({
  ready: false, error: null, folders: [], labels: [], notes: [], lockedNotes: [], vault: { exists: false, hasPin: false, triesLeft: 5, hasDeviceCopy: false },
  account: { configured: false, canAsk: false, signedIn: false, name: null, email: null, access: "none", hasServerAccount: false, sync: { lastSyncAt: null, hasChanges: false } }, sync: "idle", drive: null, driveBusy: null, update: null, draft: null, settings: DEFAULT_SETTINGS, ...derived(DEFAULT_SETTINGS),
  view: { t: "list" }, color: 0, session: null, pane: "list", sidebarOpen: false, searching: false, query: "", filter: null, find: null,
}));
const get = useStore.getState;
const set = useStore.setState;
useStore.subscribe((s) => { if (s.find && s.find.noteId !== s.session?.noteId) set({ find: null }); });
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

/** What was typed and isn't saved yet, by the stay it was typed in. */
const pending = new Map<number, () => Content>();
let timer = 0;

export function contentChanged(key: number, read: () => Content) {
  pending.set(key, read);
  clearTimeout(timer);
  timer = window.setTimeout(() => void flush(), SAVE_DELAY_MS);
}

/** Saves what was typed. False when it couldn't, and then the text stays queued for the next try. */
export function flush(): Promise<boolean> {
  clearTimeout(timer);
  // Read now, because by the time the save's turn comes the editor may be showing another note.
  const { draft } = get();
  const work = [...pending].map(([key, read]) => ({ key, content: read(), draft }));
  pending.clear();
  return enqueue(async () => {
    let saved = true;
    for (const { key, content, draft } of work) {
      try {
        await save(key, content, draft);
        set((s) => ({ account: { ...s.account, sync: { ...s.account.sync, hasChanges: true } } }));
      } catch (e) {
        console.error(e);
        saved = false;
        if (!pending.has(key)) pending.set(key, () => content);
        toast(t("save_failed"), t("retry"), () => void flush());
      }
    }
    return saved;
  });
}

/** The note each stay in the editor writes to, as last read or saved. It outlives the stay, so a last save still knows where to go. */
const noteOf = new Map<number, Note>();

/** What follows a note that has just been given an id, if it is still the open one. */
const withId = (s: State, key: number, noteId: number): Partial<State> =>
  s.session?.key === key ? { session: { ...s.session, noteId }, find: s.find && { ...s.find, noteId } } : {};

async function save(key: number, { body, doc }: Content, draft: Note | null) {
  const known = noteOf.get(key);
  if (known) {
    const saved = await api.saveNote(known.id, body, doc, known.updatedAt);
    if (!saved) return rescue(key, known, { body, doc });
    noteOf.set(key, saved);
    // Another device's text was kept beside this one, and the list doesn't know that note yet.
    if (get().notes.find((n) => n.id === saved.id)?.updatedAt !== known.updatedAt) void refresh();
    const swap = (list: Note[]) => list.map((n) => (n.id === saved?.id ? saved : n));
    if (saved) set((s) => (saved.locked ? { lockedNotes: swap(s.lockedNotes) } : { notes: swap(s.notes) }));
    return;
  }
  if (!draft || (!body.trim() && !draft.budget)) return;
  const saved = await api.createNote({ ...draft, body, doc });
  if (!saved) return;
  noteOf.set(key, saved);
  set((s) => ({ ...(saved.locked ? { lockedNotes: [saved, ...s.lockedNotes] } : { notes: [saved, ...s.notes] }), draft: s.session?.key === key ? null : s.draft, ...withId(s, key, saved.id) }));
}

/** The note was deleted on another device while it was being typed in, so what was typed becomes a new note. */
async function rescue(key: number, gone: Note, { body, doc }: Content) {
  if (!body.trim()) return;
  const saved = await api.createNote({ ...gone, body, doc });
  if (!saved) return;
  noteOf.set(key, saved);
  set((s) => withId(s, key, saved.id));
  void refresh();
}

/** Finishes with the open note: saves it, or drops it when it was left empty. */
async function leave(): Promise<boolean> {
  const stay = get().session;
  if (!(await flush())) return false;
  tellTitle(stay);
  const note = openedNote(get());
  if (note && note.deletedAt === null && !note.body.trim() && !isKept(note)) {
    if (note.id !== DRAFT_ID) await enqueue(() => api.discardNote(note.id));
    set((s) => ({ draft: null, notes: s.notes.filter((n) => n.id !== note.id), lockedNotes: s.lockedNotes.filter((n) => n.id !== note.id) }));
  }
  return true;
}
export async function beforeClose(): Promise<boolean> {
  const left = await leave();
  await namesSettled();
  return left;
}

/** An empty note stays while it has a budget, as its payments belong to it. */
const isKept = (note: Note) => note.budget > 0 && note.id !== DRAFT_ID;

/** The note's payments in Kashy go by its title. */
function tellTitle(stay: Session | null) {
  const id = stay && noteOf.get(stay.key)?.id;
  const note = id && allNotes(get()).find((n) => n.id === id);
  if (!note || note.locked || note.deletedAt !== null) return;
  if (note.budget || noteTitle(stay!.body) !== noteTitle(note.body)) nameInKashy(note.id);
}

/** Saves what was typed, and gives the open note's id once it has one. */
export async function savedId(): Promise<number | null> {
  return (await flush()) ? get().session?.noteId || null : null;
}

/* ---------- loading and changing ---------- */

async function refresh() {
  const { folders, labels, notes, settings } = await enqueue(api.snapshot);
  const vault = await enqueue(api.vaultStatus);
  const account = await enqueue(api.account);
  const lockedNotes = get().view.t === "locked" ? await enqueue(api.lockedNotes) : [];
  applySettings({ ...DEFAULT_SETTINGS, ...settings });
  set({ folders, labels, notes, vault, account, lockedNotes, ready: true });
}

async function refreshAccount() {
  set({ account: await enqueue(api.account) });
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
    if (await api.takeNewNote()) newNote();
    else if (!get().session) await openFirst();
    void onOpened();
    scheduleAutoBackup();
    // A moment later, so starting the app stays quick.
    setTimeout(checkForUpdateQuietly, 5_000);
    api.kashyHideLocked().catch(console.error);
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
  noteOf.set(key, note);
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

/** Opens at once and leaves the last note behind it, so the first letters typed never go missing. */
export function newNote() {
  const last = openedNote(get());
  const stay = get().session;
  const text = pending.get(get().session?.key ?? -1)?.().body ?? last?.body ?? "";
  void flush().then((saved) => { if (saved) tellTitle(stay); });
  if (last && last.deletedAt === null && !text.trim() && !isKept(last)) {
    if (last.id !== DRAFT_ID) void enqueue(() => api.discardNote(last.id)).catch(console.error);
    set((s) => ({ notes: s.notes.filter((n) => n.id !== last.id), lockedNotes: s.lockedNotes.filter((n) => n.id !== last.id) }));
  }
  const current = get().view;
  const locked = current.t === "locked";
  const view: View = current.t === "list" || locked ? current : { t: "list" };
  const { folder, label, priority = false } = view.t === "list" ? view : {} as { folder?: number; label?: number; priority?: boolean };
  const now = Date.now();
  const draft: Note = {
    id: DRAFT_ID, folderId: folder ?? DEFAULT_FOLDER_ID, body: "", doc: null, createdAt: now, updatedAt: now,
    pinned: false, deletedAt: null, color: 0, priority, budget: 0, locked, labels: label ? [label] : [],
  };
  set({ view, color: 0, draft, session: { key: ++sessionKey, noteId: DRAFT_ID, body: "", doc: null, isNew: true }, pane: "note", sidebarOpen: false, searching: false, find: null });
}

/** From the taskbar or Start, which may have asked before the window was ready to listen. */
export async function newNoteFromTaskbar() {
  if (!get().ready || !(await api.takeNewNote())) return;
  // An ordinary note, never one that starts out locked.
  if (get().view.t === "locked") await go({ t: "list" });
  if (get().view.t !== "locked") newNote();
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

/** Whether a note's text is on screen to look through. */
export function canFind(s: State): boolean {
  const note = openedNote(s);
  return note !== null && !(note.locked && note.deletedAt !== null) && !(isNarrow() && s.pane !== "note");
}
export const openFind = () => set((s) => (s.session ? { find: { noteId: s.session.noteId, query: s.find?.query ?? "", focus: (s.find?.focus ?? 0) + 1 } } : {}));

/* ---------- notes ---------- */

const editDraft = (patch: Partial<Note>) => set((s) => (s.draft ? { draft: { ...s.draft, ...patch } } : {}));

/** A draft has no row yet, so its changes wait with it. It may get one while typing is flushed. */
async function changeNote(id: number, patch: Partial<Note>, work: (id: number) => Promise<void>): Promise<boolean> {
  if (id === DRAFT_ID) {
    await flush();
    if (get().draft) {
      editDraft(patch);
      return true;
    }
    id = get().session?.noteId ?? DRAFT_ID;
  }
  return change(() => work(id));
}

export async function setPinned(note: Note, pinned: boolean) {
  if (pinned) await setSetting("pinnedCollapsed", false);
  await changeNote(note.id, { pinned }, (id) => api.setPinned(id, pinned));
}
export const setPriority = (note: Note, priority: boolean) => changeNote(note.id, { priority }, (id) => api.setPriority(id, priority));
/** In hundredths of a kyat; 0 takes it off. */
export const setBudget = (note: Note, budget: number) => changeNote(note.id, { budget }, (id) => api.setBudget(id, budget));
export const setNoteColor = (note: Note, color: number) => changeNote(note.id, { color }, (id) => api.setColor(id, color));
export const moveNote = (note: Note, folderId: number) => changeNote(note.id, { folderId }, (id) => api.moveNote(id, folderId));
export const setNoteLabel = (note: Note, labelId: number, on: boolean) =>
  changeNote(note.id, { labels: on ? [...note.labels, labelId] : note.labels.filter((l) => l !== labelId) }, (id) => api.setLabel(id, labelId, on));

export async function deleteNote(note: Note) {
  const open = get().session?.noteId === note.id;
  const row = await settle(note);
  const deleted = row && (await change(() => api.deleteNote(row.id))) ? row : null;
  if (open) await openFirst();
  if (!deleted || deleted.locked) return;
  const paid = await paymentCount(deleted.id);
  if (paid) toast(tn("note_deleted_payments", paid));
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

/* ---------- sync ---------- */

/** Whether notes sync on this PC: signed in, approved on the server, and not switched off here. */
export const canSync = (s: State) => s.account.signedIn && s.account.access === "approved" && s.settings.syncOn;

const RETRY_DELAYS_MS = [2_000, 5_000];
const SYNCED_SHOWN_MS = 2_000;
let syncing: Promise<void> | null = null;
let shown = 0;

/** A sync the person can see tries a passing problem again; Retry and the quiet ones make a single attempt. */
export function sync({ retries = true, visible = true } = {}): Promise<void> {
  if (!canSync(get())) return Promise.resolve();
  syncing ??= attempt(retries ? RETRY_DELAYS_MS : [], visible).finally(() => { syncing = null; });
  return syncing;
}

async function attempt(delays: number[], visible: boolean) {
  const show = (status: SyncStatus) => { if (visible) { clearTimeout(shown); set({ sync: status }); } };
  show("syncing");
  // What is being typed goes up too, and nothing that arrives can land on top of it.
  await flush();
  let outcome = await api.sync().catch(() => "failed" as const);
  for (const delay of delays) {
    if (outcome !== "retry") break;
    await new Promise((resolve) => setTimeout(resolve, delay));
    if (!canSync(get())) { outcome = "stopped"; break; }
    outcome = await api.sync().catch(() => "failed" as const);
  }
  await takeChanges();
  if (outcome === "done") {
    show("synced");
    if (visible) shown = window.setTimeout(() => set({ sync: "idle" }), SYNCED_SHOWN_MS);
  } else show(outcome === "retry" || outcome === "failed" ? "failed" : "idle");
}

/** Shows what sync or a restore brought in. */
export async function takeChanges() {
  await refresh().catch(console.error);
  await followOpenNote();
}

/** Shows the open note's new text when another device changed it. Something typed meanwhile stays, and `save` keeps both. */
async function followOpenNote() {
  const { session } = get();
  const known = session && noteOf.get(session.key);
  if (!session || !known || pending.has(session.key)) return;
  const now = allNotes(get()).find((n) => n.id === known.id);
  if (!now) {
    sessionKey++;
    set({ session: null });
    return openFirst();
  }
  if (now.updatedAt === known.updatedAt) return;
  const note = await enqueue(() => api.getNote(known.id));
  if (!note || pending.has(session.key) || get().session?.key !== session.key) return;
  const key = ++sessionKey;
  noteOf.set(key, note);
  set({ session: { key, noteId: note.id, body: note.body, doc: note.doc, isNew: false } });
}

/** Syncs, or finds out whether an account that can't yet has been approved. */
export async function onOpened() {
  if (canSync(get())) return sync();
  if (!get().account.signedIn) return;
  await api.refreshAccount().catch(console.error);
  await refreshAccount();
  await sync();
}

const FOCUS_SYNC_MS = 60_000;

/** Coming back to the window counts as opening the app, unless it was only a moment. */
export function onFocus() {
  checkForUpdateQuietly();
  const note = openedNote(get());
  if (note && !note.locked && note.deletedAt === null) void readKashy(note.id);
  const last = get().account.sync.lastSyncAt ?? 0;
  if (Date.now() - last > FOCUS_SYNC_MS) void onOpened();
}
export const onBlur = () => sync({ retries: false, visible: false });

export const browserPage = () => ({ title: "Notenest", done: t("browser_done"), cancelled: t("browser_cancelled") });

/** Both go through Google in the browser. Returns what went wrong, or null. */
export async function signIn(): Promise<SignInResult | null> {
  const result = await api.signIn(browserPage()).catch(() => "serverFailed" as const);
  await refreshAccount();
  if (result === "ok") void sync();
  return result === "ok" || result === "cancelled" ? null : result;
}
export async function requestSync(): Promise<SignInResult | null> {
  const result = await api.requestSync(browserPage()).catch(() => "serverFailed" as const);
  await refreshAccount();
  if (result === "ok") void sync();
  return result === "ok" || result === "cancelled" ? null : result;
}

async function leavePriority() {
  const { view } = get();
  if (view.t === "list" && view.priority && !canSync(get())) await go({ t: "list" });
}

export async function signOut() {
  await enqueue(api.signOut).catch(console.error);
  set({ sync: "idle", driveBusy: null });
  await refreshDrive();
  await refreshAccount();
  await leavePriority();
}

export async function deleteAccount(): Promise<boolean> {
  const gone = await api.deleteAccount().catch(() => false);
  set({ sync: "idle" });
  await refreshDrive();
  await refreshAccount();
  return gone;
}

export async function setSyncOn(on: boolean) {
  if (!on) await api.stopSync();
  await setSetting("syncOn", on);
  if (on) return sync();
  set({ sync: "idle" });
}

/* ---------- updates ---------- */

const UPDATE_CHECK_MS = 60 * 60_000;
let updateCheckedAt = 0;

/** Throws when it couldn't find out. */
export async function checkForUpdate(): Promise<boolean> {
  const found = await api.checkUpdate();
  updateCheckedAt = Date.now();
  set({ update: found?.version ?? null });
  return found !== null;
}

/**
 * On opening and on coming back, since the window can stay open for days. Being offline is nothing to tell anyone
 * about; the next time tries again.
 */
function checkForUpdateQuietly() {
  if (Date.now() - updateCheckedAt > UPDATE_CHECK_MS) void checkForUpdate().catch(() => {});
}

/* ---------- automatic backup ---------- */

export async function refreshDrive() {
  await enqueue(api.driveStatus).then((drive) => set({ drive }), console.error);
}

const AUTO_BACKUP_DAYS = { OFF: 0, DAILY: 1, EVERY_3_DAYS: 3, WEEKLY: 7 };
const AUTO_CHECK_MS = 10 * 60_000;
const DAY_MS = 86_400_000;

/** Runs while the app is open, once the last backup is old enough. One that needs the person waits for Settings. */
async function autoBackup() {
  const { account, settings, driveBusy } = get();
  const days = AUTO_BACKUP_DAYS[settings.autoBackup];
  if (!days || !account.signedIn || !account.email || driveBusy) return;
  await refreshDrive();
  const { drive } = get();
  if (!drive || drive.autoPaused || (drive.lastBackupAt !== null && Date.now() - drive.lastBackupAt < days * DAY_MS)) return;
  if (!(await flush())) return;
  const result = await api.driveAuto().catch(() => "retry" as const);
  await refreshDrive();
  if (result === "done") await takeChanges();
}

/** The first check waits a little, so starting the app stays quick. */
export function scheduleAutoBackup() {
  setTimeout(() => void autoBackup(), 60_000);
  setInterval(() => void autoBackup(), AUTO_CHECK_MS);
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
  nameInKashy(row.id);
  if (open) await openFirst();
  const was = before as Note | null;
  toast(t("note_locked_hidden"), t("undo"), () => { if (was) void change(() => api.undoLock(was.id, was.body, was.doc)).then(() => nameInKashy(was.id)); });
}

export async function unlockNote(note: Note) {
  const open = get().session?.noteId === note.id;
  const row = await settle(note);
  if (!row || !(await change(() => api.unlockNote(row.id)))) return;
  nameInKashy(row.id);
  if (open) await openFirst();
  toast(t("note_unlocked", nameOfFolder(row.folderId)), t("undo"), () => void change(() => api.lockNote(row.id)).then(() => nameInKashy(row.id)));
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
