import { api, type Folder, type Label, type Note } from "../api";
import { t } from "../i18n";
import { colorName, folderName, NOTE_COLORS, noteTitle } from "../lib/notes";
import {
  allNotes, canSync, createFolder, createLabel, deleteFolder, deleteForever, deleteLabel, deleteNote, labelProblem, moveNote, renameFolder, renameLabel,
  restoreNote, setNoteColor, setNoteLabel, setPinned, setPriority, unlockNote, useStore,
} from "../store";
import { lockFrom } from "./locked";
import { askName, confirm, DialogCard } from "./Dialog";
import { Icon } from "./Icon";
import { closeDialog, closeMenu, MenuItem, openDialog, openMenu, toast, type under } from "./overlay";

export const newFolder = () =>
  askName({ title: t("new_folder"), action: t("create"), placeholder: t("folder_name"), done: (name) => void createFolder(name) });

export const newLabel = (then?: (id: number) => void) =>
  askName({
    title: t("new_label"), action: t("create"), placeholder: t("label_name"), problem: labelProblem(),
    done: (name) => void createLabel(name).then((id) => { if (id !== null) then?.(id); }),
  });

const pick = (run: () => void) => () => { closeMenu(); run(); };

export function folderMenu(f: Folder, x: number, y: number) {
  const name = folderName(f);
  openMenu({
    from: "", x, y, content: (
      <>
        <div className="mt">{name}</div>
        <MenuItem icon="Pencil" label={t("rename")} onClick={pick(() => askName({ title: t("rename_folder"), action: t("save"), placeholder: t("folder_name"), initial: name, done: (v) => void renameFolder(f.id, v) }))} />
        {f.id !== 1 && <MenuItem icon="Delete" red label={t("delete_folder")} onClick={pick(() => confirm(t("delete_folder_title", name), t("delete_folder_message"), t("delete"), () => void deleteFolder(f.id)))} />}
      </>
    ),
  });
}

export function labelMenu(l: Label, x: number, y: number) {
  openMenu({
    from: "", x, y, content: (
      <>
        <div className="mt">{l.name}</div>
        <MenuItem icon="Pencil" label={t("rename")} onClick={pick(() => askName({ title: t("rename_label"), action: t("save"), placeholder: t("label_name"), initial: l.name, problem: labelProblem(l.id), done: (v) => void renameLabel(l.id, v) }))} />
        <MenuItem icon="Delete" red label={t("delete")} onClick={pick(() => confirm(t("delete_folder_title", l.name), t("delete_label_message"), t("delete"), () => void deleteLabel(l.id)))} />
      </>
    ),
  });
}

const useNote = (note: Note) => useStore((s) => allNotes(s).find((n) => n.id === note.id)) ?? note;

function ColorGrid({ note }: { note: Note }) {
  const { color } = useNote(note);
  return (
    <div className="cg" role="radiogroup" aria-label={t("note_color")}>
      {NOTE_COLORS.map((name, i) => (
        <button key={name} type="button" role="radio" data-v={i} aria-checked={color === i} onClick={() => void setNoteColor(note, i)}>
          <i style={{ background: `var(--nc${i})` }}><Icon name="CheckBold" size={15} /></i>{colorName(i)}
        </button>
      ))}
    </div>
  );
}

async function togglePriority(note: Note) {
  await setPriority(note, !note.priority);
  toast(t(note.priority ? "priority_removed" : "priority_added"), t("undo"), () => void setPriority(note, note.priority));
}

export function noteMenu(note: Note, at: ReturnType<typeof under> | { x: number; y: number }, from = "") {
  if (note.deletedAt !== null) {
    openMenu({
      from, ...at, content: (
        <>
          <MenuItem icon="Restore" label={t("restore")} onClick={pick(() => void restoreNote(note.id))} />
          <MenuItem icon="Delete" red label={t("delete_forever")} onClick={pick(() => void deleteForever(note.id))} />
        </>
      ),
    });
    return;
  }
  openMenu({
    from, ...at, content: (
      <>
        <div className="mt">{noteTitle(note.body) ?? t("new_note")}</div>
        {useStore.getState().settings.noteColors && <><ColorGrid note={note} /><div className="ms" /></>}
        <MenuItem icon={note.pinned ? "PushPin" : "PushPinOutline"} label={t(note.pinned ? "unpin" : "pin")} onClick={pick(() => void setPinned(note, !note.pinned))} />
        {canSync(useStore.getState()) && !note.locked && (
          <MenuItem icon={note.priority ? "StarFilled" : "Star"} label={t(note.priority ? "remove_from_priority" : "add_to_priority")} onClick={pick(() => void togglePriority(note))} />
        )}
        <MenuItem icon="MoveToFolder" label={t("move")} onClick={pick(() => moveDialog(note))} />
        <MenuItem icon="Tag" label={t("labels")} onClick={pick(() => labelsDialog(note))} />
        <MenuItem icon={note.locked ? "Unlock" : "Lock"} label={t(note.locked ? "unlock" : "lock_note")} onClick={pick(() => void (note.locked ? unlockNote(note) : lockFrom(note)))} />
        <div className="ms" />
        <MenuItem icon="Delete" red label={t("delete")} onClick={pick(() => void deleteNote(note))} />
      </>
    ),
  });
}

function MoveDialog({ note }: { note: Note }) {
  const folders = useStore((s) => s.folders);
  return (
    <DialogCard title={t("move_to")} actions={[{ label: t("cancel") }]}>
      <div className="box">
        {folders.map((f) => (
          <MenuItem key={f.id} icon="Folder" label={folderName(f)} checked={f.id === note.folderId} disabled={f.id === note.folderId}
            onClick={() => { closeDialog(); void moveNote(note, f.id); }} />
        ))}
      </div>
    </DialogCard>
  );
}
const moveDialog = (note: Note) => openDialog(<MoveDialog note={note} />);

function LabelsDialog({ note }: { note: Note }) {
  const labels = useStore((s) => s.labels);
  const now = useNote(note);
  return (
    <DialogCard title={t("labels")} actions={[{ label: t("done"), primary: true }]}>
      {!labels.length && <p className="sec">{t("no_labels_yet")}</p>}
      <div className="box">
        {labels.map((l) => {
          const on = now.labels.includes(l.id);
          return (
            <button key={l.id} className="mi" type="button" role="checkbox" aria-checked={on} onClick={() => void setNoteLabel(now, l.id, !on)}>
              <Icon name="Tag" size={16} /><span>{l.name}</span>{on && <span className="tick"><Icon name="Check" size={17} /></span>}
            </button>
          );
        })}
        <button className="mi" type="button" style={{ color: "var(--accent)" }}
          onClick={() => newLabel((id) => void setNoteLabel(now, id, true).then(() => labelsDialog(now)))}>
          <Icon name="Plus" size={16} /><span>{t("new_label")}</span>
        </button>
      </div>
    </DialogCard>
  );
}
export const labelsDialog = (note: Note) => openDialog(<LabelsDialog note={note} />);

/** Windows cuts off a longer address when it hands it to the mail app. */
const MAILTO_LIMIT = 2000;

export function shareDialog(title: string, text: string) {
  const mail = `mailto:?subject=${encodeURIComponent(title)}&body=${encodeURIComponent(text.replaceAll("\n", "\r\n"))}`;
  openDialog(
    <DialogCard title={t("share_with", title)} actions={[{ label: t("cancel") }]}>
      <div className="box">
        <MenuItem icon="Compose" label={t("copy_text")} onClick={() => { closeDialog(); void navigator.clipboard.writeText(text).then(() => toast(t("copied"))); }} />
        {mail.length <= MAILTO_LIMIT && (
          <MenuItem icon="Share" label={t("mail")} onClick={() => { closeDialog(); api.openLink(mail).catch(() => toast(t("action_failed"))); }} />
        )}
      </div>
    </DialogCard>,
  );
}
