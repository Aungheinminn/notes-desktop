import { memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import type { Note } from "../api";
import { t, tn } from "../i18n";
import { arrange, cardDate, colorName, daysLeft, folderName, NOTE_COLORS, RETENTION_DAYS, type View } from "../lib/notes";
import { emptyDeleted, listed, newNote, openNote, openSearch, setColorFilter, setSetting, useStore } from "../store";
import { noteMenu } from "./actions";
import { confirm } from "./Dialog";
import { Icon } from "./Icon";
import { NoteTitle } from "./NoteTitle";
import { DRAG_TYPE } from "./Sidebar";

function useTitle(view: View): string {
  const { folders, labels } = useStore();
  if (view.t === "deleted") return t("recently_deleted");
  if (view.t === "settings") return t("settings");
  if (view.t === "locked") return t("locked_notes");
  if (view.priority) return t("priority_sync");
  if (view.label) return labels.find((l) => l.id === view.label)?.name ?? "";
  const folder = folders.find((f) => f.id === view.folder);
  return folder ? folderName(folder) : t("all_notes");
}

/** The color filter, with a chevron at whichever end has more to show. */
function ColorChips() {
  const color = useStore((s) => s.color);
  const strip = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState({ left: false, right: false });

  const update = () => {
    const el = strip.current!;
    setMore({ left: el.scrollLeft > 4, right: el.scrollLeft < el.scrollWidth - el.clientWidth - 4 });
  };
  useLayoutEffect(() => {
    const observer = new ResizeObserver(update);
    observer.observe(strip.current!);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const el = strip.current!;
    const chip = el.children[color] as HTMLElement;
    el.scrollTo({ left: color ? chip.offsetLeft - (el.clientWidth - chip.offsetWidth) / 2 : 0 });
  }, [color]);

  const move = (direction: number) => {
    const el = strip.current!;
    const max = el.scrollWidth - el.clientWidth;
    const to = el.scrollLeft + direction * (el.clientWidth - 110);
    el.scrollTo({ left: to < 60 ? 0 : to > max - 60 ? max : to, behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  };

  return (
    <div className="chipw">
      <div className="chips" role="radiogroup" aria-label={t("filter_by_color")} ref={strip} onScroll={update}>
        {NOTE_COLORS.map((name, i) => (
          <button key={name} className="chip" type="button" role="radio" aria-checked={color === i} onClick={() => setColorFilter(i)}>
            {i ? <><i className="dot" style={{ background: `var(--nc${i})` }} />{colorName(i)}</> : t("all_colors")}
          </button>
        ))}
      </div>
      {more.left && <div className="chn lf"><button type="button" aria-label={t("prev_colors")} onClick={() => move(-1)}><Icon name="Chevron" size={16} /></button></div>}
      {more.right && <div className="chn rt"><button type="button" aria-label={t("next_colors")} onClick={() => move(1)}><Icon name="Chevron" size={16} /></button></div>}
    </div>
  );
}

const Card = memo(function Card({ note, current, date, colors }: { note: Note; current: boolean; date: string; colors: boolean }) {
  return (
    <button className={`card${colors ? "" : " plain"}`} type="button" draggable={note.id !== 0} aria-current={current || undefined} style={{ "--nc": `var(--nc${note.color})` } as CSSProperties}
      onClick={() => void openNote(note.id)}
      onContextMenu={(e) => { e.preventDefault(); noteMenu(note, { x: e.clientX, y: e.clientY }); }}
      onDragStart={(e) => { e.dataTransfer.setData(DRAG_TYPE, String(note.id)); e.dataTransfer.effectAllowed = "move"; }}>
      <span className="ti"><NoteTitle note={note} /></span>
      {note.pinned && <span className="pinned" title={t("pinned")}><Icon name="PushPin" size={13} /></span>}
      <span className="da">{date}</span>
    </button>
  );
});

function DeletedCard({ note, current }: { note: Note; current: boolean }) {
  return (
    <button className="card plain" type="button" aria-current={current || undefined} onClick={() => void openNote(note.id)}
      onContextMenu={(e) => { e.preventDefault(); noteMenu(note, { x: e.clientX, y: e.clientY }); }}>
      <span className="two"><span className="ti"><NoteTitle note={note} /></span><span className="sec">{tn("days_left", daysLeft(note.deletedAt!))}</span></span>
    </button>
  );
}

/** Moves on at midnight and keeps up with a clock change, so "Today" never goes stale in an open window. */
function useMinute() {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), 60_000);
    return () => clearInterval(timer);
  }, []);
}

export function NoteList() {
  useMinute();
  const state = useStore();
  const { view, settings, color, session } = state;
  const title = useTitle(view);
  const notes = listed(state);
  const body = useRef<HTMLDivElement>(null);
  const isDeleted = view.t === "deleted";
  useLayoutEffect(() => { body.current!.scrollTop = 0; }, [view, color]);

  const sections = isDeleted ? [] : arrange(notes, settings);
  const time = (n: Note) => cardDate(settings.sort === "CREATED" ? n.createdAt : n.updatedAt);

  return (
    <section className="list">
      <div className="list-h">
        <div className="lt">
          <h2>{title}</h2>
          {!isDeleted && <button className="ib ac nar" type="button" aria-label={t("search")} title={`${t("search")} (Ctrl+K)`} onClick={openSearch}><Icon name="Search" /></button>}
          {!isDeleted && <button className="ib ac nar" type="button" aria-label={t("new_note")} title={`${t("new_note")} (Ctrl+N)`} onClick={() => void newNote()}><Icon name="Compose" /></button>}
          {isDeleted && notes.length > 0 && (
            <button className="link" type="button" onClick={() => confirm(tn("empty_recently_deleted_title", notes.length), t("empty_recently_deleted_message"), t("delete"), () => void emptyDeleted())}>{t("empty")}</button>
          )}
        </div>
      </div>
      {!isDeleted && settings.noteColors && <ColorChips />}
      <div className="list-b" ref={body}>
        {isDeleted && <><p className="hint">{t("recently_deleted_hint", RETENTION_DAYS)}</p><div>{notes.map((n) => <DeletedCard key={n.id} note={n} current={session?.noteId === n.id} />)}</div></>}
        {!isDeleted && !notes.length && <p className="empty">{color && settings.noteColors ? t("no_color_notes", colorName(color)) : t(view.t === "locked" ? "no_locked_notes" : view.t === "list" && view.priority ? "no_priority_notes" : "no_notes")}</p>}
        {sections.map((s) => {
          const folded = s.kind === "pinned" && settings.pinnedCollapsed;
          return (
            <div key={s.label}>
              {s.kind === "pinned" ? (
                <button className="gh" type="button" aria-expanded={!folded} onClick={() => void setSetting("pinnedCollapsed", !folded)}>{s.label}<span className="sec">{s.notes.length}</span><Icon name="Chevron" size={15} /></button>
              ) : (s.kind === "date" || sections.length > 1) && <h3 className="gh">{s.label}</h3>}
              {!folded && <div>{s.notes.map((n) => <Card key={n.id} note={n} current={session?.noteId === n.id} date={time(n)} colors={settings.noteColors} />)}</div>}
            </div>
          );
        })}
      </div>
    </section>
  );
}
