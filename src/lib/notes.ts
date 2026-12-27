import type { Note, Settings } from "../api";
import { lang, t, tn, type Lang } from "../i18n";
import { CHECKED, markColor, parseDoc, UNCHECKED } from "./richdoc";

export const NOTE_COLORS = ["default", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"] as const;
export const colorName = (i: number) => t(`note_color_${NOTE_COLORS[i] ?? "default"}`);
export const DEFAULT_FOLDER_ID = 1;
export const RETENTION_DAYS = 30;
const DAY = 86_400_000;

export type View =
  | { t: "list"; folder?: number; label?: number; priority?: true }
  | { t: "deleted" }
  | { t: "locked" }
  | { t: "settings" };

export const folderName = (f: { id: number; name: string }) => (f.id === DEFAULT_FOLDER_ID && f.name === "Notes" ? t("notes") : f.name);

const textLines = (body: string) => body.split("\n").map((l) => l.trim()).filter(Boolean);
export const noteTitle = (body: string): string | null => textLines(body)[0] ?? null;

/** The line under a title in search: the one that matched, or the first after the title. */
export function searchPreview(body: string, query: string): { text: string; matched: boolean } | null {
  const rest = textLines(body).slice(1).map((l) => (l.startsWith(UNCHECKED) || l.startsWith(CHECKED) ? l.slice(2).trim() : l)).filter(Boolean);
  const q = query.trim().toLowerCase();
  const hit = q ? rest.find((l) => l.toLowerCase().includes(q)) : undefined;
  if (hit) return { text: hit, matched: true };
  return rest.length ? { text: rest[0], matched: false } : null;
}

/** The text color of each character of the title, or null when it has none, which is nearly every note. */
export function titleColors(note: Pick<Note, "body" | "doc">): number[] | null {
  const title = noteTitle(note.body);
  if (!title || !note.doc?.includes('"colors"')) return null;
  const line = parseDoc(note.doc)?.find((l) => !l.embed && l.text.trim());
  const start = line?.text.indexOf(title) ?? -1;
  if (!line || start < 0) return null;
  const colors = Array.from({ length: title.length }, (_, i) => markColor(line.marks[start + i] ?? 0));
  return colors.some(Boolean) ? colors : null;
}

/** In the ordinary lists, counts and search. */
export const isLive = (n: Note) => n.deletedAt === null && !n.locked;

export function inView(notes: Note[], view: View): Note[] {
  if (view.t === "deleted") return notes.filter((n) => n.deletedAt !== null).sort((a, b) => b.deletedAt! - a.deletedAt! || b.id - a.id);
  if (view.t === "settings") return [];
  if (view.t === "locked") return notes.filter((n) => n.locked && n.deletedAt === null);
  return notes.filter((n) => isLive(n) && (!view.folder || n.folderId === view.folder) && (!view.label || n.labels.includes(view.label)) && (!view.priority || n.priority));
}

export interface Section { kind: "pinned" | "all" | "date"; label: string; notes: Note[] }

const startOfDay = (ms: number) => new Date(ms).setHours(0, 0, 0, 0);
/** Whole calendar days between two moments; rounding absorbs the hour a clock change adds or takes. */
export const daysAgo = (ms: number, now: number) => Math.round((startOfDay(now) - startOfDay(ms)) / DAY);

const locale = (l: Lang = lang()) => (l === "my" ? "my" : "en-US");
const format = (ms: number, o: Intl.DateTimeFormatOptions) => new Date(ms).toLocaleString(locale(), o);
const clock = (ms: number) => format(ms, { hour: "numeric", minute: "2-digit" });

function sectionLabel(ms: number, now: number): string {
  const d = daysAgo(ms, now);
  if (d <= 0) return t("today");
  if (d === 1) return t("yesterday");
  if (d < 7) return t("previous_7_days");
  if (d < 30) return t("previous_30_days");
  const year = new Date(ms).getFullYear();
  return year === new Date(now).getFullYear() ? format(ms, { month: "long" }) : String(year);
}

export function arrange(notes: Note[], settings: Pick<Settings, "sort" | "groupByDate">, now = Date.now()): Section[] {
  const { sort, groupByDate } = settings;
  const time = (n: Note) => (sort === "CREATED" ? n.createdAt : n.updatedAt);
  const title = (n: Note) => (noteTitle(n.body) ?? "").toLowerCase();
  const sorted = [...notes].sort((a, b) => {
    if (sort !== "TITLE") return time(b) - time(a) || b.id - a.id;
    const [x, y] = [title(a), title(b)];
    return x < y ? -1 : x > y ? 1 : b.id - a.id;
  });
  const pinned = sorted.filter((n) => n.pinned);
  const others = sorted.filter((n) => !n.pinned);
  const out: Section[] = [];
  if (pinned.length) out.push({ kind: "pinned", label: t("pinned"), notes: pinned });
  if (!groupByDate || sort === "TITLE") {
    if (others.length) out.push({ kind: "all", label: t("notes"), notes: others });
    return out;
  }
  for (const n of others) {
    const label = sectionLabel(time(n), now);
    const last = out.at(-1);
    if (last?.kind === "date" && last.label === label) last.notes.push(n);
    else out.push({ kind: "date", label, notes: [n] });
  }
  return out;
}

export function cardDate(ms: number, now = Date.now()): string {
  const d = daysAgo(ms, now);
  if (d <= 0) return clock(ms);
  if (d === 1) return t("yesterday");
  if (d < 7) return format(ms, { weekday: "long" });
  const sameYear = new Date(ms).getFullYear() === new Date(now).getFullYear();
  return format(ms, { month: "short", day: "numeric", year: sameYear ? undefined : "numeric" });
}

export function editorDate(ms: number): string {
  if (lang() === "my") return format(ms, { dateStyle: "long", timeStyle: "short" });
  return `${new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" })} at ${clock(ms)}`;
}

export const daysLeft = (deletedAt: number, now = Date.now()) => Math.max(0, Math.ceil((deletedAt + RETENTION_DAYS * DAY - now) / DAY));

/** How "Last synced" reads. */
export function syncAgo(ms: number, now = Date.now()): string {
  const minutes = Math.floor((now - ms) / 60_000);
  if (minutes < 1) return t("sync_just_now");
  if (minutes < 60) return tn("sync_minutes_ago", minutes);
  const d = daysAgo(ms, now);
  if (d === 0) return t("sync_today_at", clock(ms));
  if (d === 1) return t("sync_yesterday_at", clock(ms));
  const sameYear = new Date(ms).getFullYear() === new Date(now).getFullYear();
  return t("sync_date_at", format(ms, { month: "short", day: "numeric", year: sameYear ? undefined : "numeric" }), clock(ms));
}

/** `text` split into runs that share a color and are inside or outside a match of `query`. */
export function highlight(text: string, query: string, colors: number[] | null = null): { text: string; hit: boolean; color: number }[] {
  const q = query.trim().toLowerCase();
  const lower = text.toLowerCase();
  const hits = new Set<number>();
  // Lowercasing can change a string's length in a few scripts, and then the offsets would mark the wrong letters.
  if (q && lower.length === text.length) {
    for (let i = lower.indexOf(q); i >= 0; i = lower.indexOf(q, i + q.length)) {
      for (let j = 0; j < q.length; j++) hits.add(i + j);
    }
  }
  const out: { text: string; hit: boolean; color: number }[] = [];
  for (let i = 0; i < text.length; i++) {
    const hit = hits.has(i);
    const color = colors?.[i] ?? 0;
    const last = out.at(-1);
    if (last && last.hit === hit && last.color === color) last.text += text[i];
    else out.push({ text: text[i], hit, color });
  }
  return out;
}
