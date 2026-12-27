import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { Note } from "../api";
import { t } from "../i18n";
import { cardDate, colorName, folderName, isLive, NOTE_COLORS, noteTitle, searchPreview } from "../lib/notes";
import { go, nameOfFolder, openFromSearch, useStore, type SearchFilter } from "../store";
import { Modal } from "./Dialog";
import { Icon } from "./Icon";
import { Marked, NoteTitle } from "./NoteTitle";

interface Row { key: string; run: () => void; content: ReactNode }
interface Group { title: string; rows: Row[] }

const RECENT = 5;
const Dot = ({ color }: { color: number }) => <i className="dot" style={{ background: `var(--nc${color})` }} />;

const close = () => useStore.setState({ searching: false });

export function Search() {
  const { folders, labels, notes, settings, view, query, filter } = useStore();
  /** Choosing which folder or color to search in, before one is picked. */
  const [step, setStep] = useState<"folder" | "color" | null>(null);
  const [at, setAt] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const results = useRef<HTMLDivElement>(null);
  useEffect(() => input.current!.select(), []);
  useLayoutEffect(() => { setAt(0); results.current!.scrollTop = 0; }, [query, filter, step]);

  const setQuery = (q: string) => useStore.setState({ query: q });
  const setFilter = (f: SearchFilter | null) => { setStep(null); useStore.setState({ filter: f, query: "" }); input.current!.focus(); };
  const ask = (s: "folder" | "color") => { setStep(s); setQuery(""); input.current!.focus(); };

  const q = query.trim().toLowerCase();
  const live = notes.filter(isLive).sort((a, b) => b.updatedAt - a.updatedAt || b.id - a.id);
  const count = (test: (n: Note) => boolean) => live.filter(test).length;
  const has = (text: string) => text.toLowerCase().includes(q);

  const line = (key: string, icon: ReactNode, name: string, total: number, run: () => void, opens = false): Row => ({
    key, run, content: <>{icon}<span className="n"><Marked text={name} query={query} /></span><span className="c">{total}</span>{opens && <Icon name="Chevron" size={14} />}</>,
  });
  const hit = (n: Note): Row => {
    const preview = searchPreview(n.body, query);
    return {
      key: `note-${n.id}`, run: () => void openFromSearch(n.id), content: (
        <>
          {settings.noteColors && <i className="bar" style={{ background: `var(--nc${n.color})` }} />}
          <span className="n"><b><NoteTitle note={n} query={query} /></b><small>{preview ? <Marked text={preview.text} query={preview.matched ? query : ""} /> : t("no_additional_text")}</small></span>
          <span className="c">{nameOfFolder(n.folderId)} · {cardDate(n.updatedAt)}</span>
        </>
      ),
    };
  };

  const groups: Group[] = [];
  const add = (title: string, rows: Row[]) => { if (rows.length) groups.push({ title, rows }); };
  const inFolder = (id: number) => (n: Note) => n.folderId === id;
  const matching = folders.filter((f) => has(folderName(f)));

  if (step === "folder") {
    add(t("notes_in_folders"), matching.map((f) => line(`f${f.id}`, <Icon name="Folder" />, folderName(f), count(inFolder(f.id)), () => setFilter({ t: "folder", id: f.id }), true)));
  } else if (step === "color") {
    add(t("notes_with_color"), NOTE_COLORS.map((_, i) => i).filter((i) => i > 0 && has(colorName(i)))
      .map((i) => line(`c${i}`, <Dot color={i} />, colorName(i), count((n) => n.color === i), () => setFilter({ t: "color", id: i }), true)));
  } else if (!q && !filter) {
    const here = view.t === "list" && view.folder ? view.folder : null;
    add(t("suggested"), [
      ...(here ? [line("here", <Icon name="Search" />, t("search_in", nameOfFolder(here)), count(inFolder(here)), () => setFilter({ t: "folder", id: here }), true)] : []),
      line("folders", <Icon name="Folder" />, t("notes_in_folders"), folders.length, () => ask("folder"), true),
      line("labels", <Icon name="Tag" />, t("notes_with_labels"), count((n) => n.labels.length > 0), () => setFilter({ t: "labels" }), true),
      ...(settings.noteColors ? [line("colors", <Icon name="Palette" />, t("notes_with_color"), count((n) => n.color > 0), () => ask("color"), true)] : []),
    ]);
    add(t("recent"), live.slice(0, RECENT).map(hit));
  } else {
    const labelled = new Set(labels.filter((l) => q && has(l.name)).map((l) => l.id));
    const kept = live.filter((n) =>
      (!filter || (filter.t === "folder" ? n.folderId === filter.id : filter.t === "color" ? n.color === filter.id : n.labels.length > 0)) &&
      (!q || has(n.body) || (filter?.t === "labels" && n.labels.some((l) => labelled.has(l)))));
    if (!filter) {
      add(t("folders"), matching.map((f) => line(`f${f.id}`, <Icon name="Folder" />, folderName(f), count(inFolder(f.id)), () => void go({ t: "list", folder: f.id }))));
      add(t("labels"), labels.filter((l) => has(l.name)).map((l) => line(`l${l.id}`, <Icon name="Tag" />, l.name, count((n) => n.labels.includes(l.id)), () => void go({ t: "list", label: l.id }))));
    }
    const byTitle = (n: Note) => has(noteTitle(n.body) ?? "");
    add(t("notes"), [...kept.filter(byTitle), ...kept.filter((n) => !byTitle(n))].map(hit));
  }
  const rows = groups.flatMap((g) => g.rows);

  const nothing = filter?.t === "color"
    ? q ? t("no_results_in_color", query.trim(), colorName(filter.id)) : t("no_color_notes", colorName(filter.id))
    : filter?.t === "labels" && !q ? t("no_notes_with_labels") : t(q ? "no_results" : "no_notes");

  const tag = filter?.t === "folder" ? { name: nameOfFolder(filter.id), icon: <Icon name="Folder" size={14} /> }
    : filter?.t === "color" ? { name: colorName(filter.id), icon: <Dot color={filter.id} /> }
    : filter ? { name: t("labels"), icon: <Icon name="Tag" size={14} /> }
    : step === "folder" ? { name: t("folders"), icon: <Icon name="Folder" size={14} /> }
    : step === "color" ? { name: t("colors"), icon: <Icon name="Palette" size={14} /> } : null;

  const move = (to: number) => {
    if (!rows.length) return;
    const next = (to + rows.length) % rows.length;
    setAt(next);
    if (next === 0) results.current!.scrollTop = 0;
    else document.getElementById(`hit-${next}`)?.scrollIntoView({ block: "nearest" });
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); move(at + (e.key === "ArrowDown" ? 1 : -1)); }
    else if (e.key === "Enter") { e.preventDefault(); rows[at]?.run(); }
    else if (e.key === "Tab") e.preventDefault();
    else if (e.key === "Backspace" && !query && tag) {
      setStep(filter?.t === "folder" || filter?.t === "color" ? filter.t : null);
      useStore.setState({ filter: null });
    }
  };

  let index = -1;
  return (
    <Modal className="spot" label={t("search")} onClose={close}>
      <div className="spb">
        <div className="find">
          <Icon name="Search" size={18} />
          <span id="tok">{tag && <span className="tok">{tag.icon}<span>{tag.name}</span><button type="button" aria-label={t("remove_search_filter", tag.name)} onClick={() => setFilter(null)}><Icon name="Close" size={11} /></button></span>}</span>
          <input ref={input} type="text" role="combobox" aria-expanded aria-controls="search-results" aria-activedescendant={rows.length ? `hit-${at}` : undefined} aria-label={t("search")}
            placeholder={t("search_placeholder")} autoComplete="off" spellCheck={false} autoFocus value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={onKeyDown} />
          <button className="ib" type="button" aria-label={t("close_search")} onClick={close}><Icon name="Close" size={14} /></button>
        </div>
        <div className="sres" id="search-results" role="listbox" ref={results} onMouseDown={(e) => e.preventDefault()}>
          {groups.map((g) => (
            <div key={g.title} role="group" aria-label={g.title}>
              <h3>{g.title}</h3>
              {g.rows.map((r) => {
                const i = ++index;
                return <button key={r.key} id={`hit-${i}`} className="hit" type="button" role="option" tabIndex={-1} aria-selected={i === at} onPointerMove={() => { if (i !== at) setAt(i); }} onClick={r.run}>{r.content}</button>;
              })}
            </div>
          ))}
          {!rows.length && <p className="empty">{nothing}</p>}
        </div>
        <div className="skeys"><span><kbd>↑↓</kbd> {t("keys_move")}</span><span><kbd>Enter</kbd> {t("keys_open")}</span><span><kbd>Esc</kbd> {t("keys_close")}</span></div>
      </div>
    </Modal>
  );
}
