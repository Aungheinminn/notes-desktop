import type { Note } from "../api";
import { t } from "../i18n";
import { highlight, noteTitle, titleColors } from "../lib/notes";
import { colorHex, isCustom } from "../lib/richdoc";

export function Marked({ text, query, colors = null }: { text: string; query: string; colors?: number[] | null }) {
  return highlight(text, query, colors).map((run, i) => {
    const color = run.color ? (isCustom(run.color) ? colorHex(run.color) : `var(--tc${run.color})`) : undefined;
    return run.hit ? <mark key={i} style={{ color }}>{run.text}</mark> : <span key={i} style={{ color }}>{run.text}</span>;
  });
}

export function NoteTitle({ note, query = "" }: { note: Note; query?: string }) {
  const name = noteTitle(note.body) ?? t(note.locked && note.deletedAt !== null ? "locked_note" : "new_note");
  return <Marked text={name} query={query} colors={titleColors(note)} />;
}
