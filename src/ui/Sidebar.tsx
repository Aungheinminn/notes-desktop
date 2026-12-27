import { useState, type DragEvent, type MouseEvent, type ReactNode } from "react";
import { t } from "../i18n";
import { colorName, folderName, isLive, NOTE_COLORS, syncAgo, type View } from "../lib/notes";
import { allNotes, canSync, go, moveNote, newNote, openSearch, setSetting, sync, useStore } from "../store";
import { folderMenu, labelMenu, newFolder, newLabel } from "./actions";
import { Icon } from "./Icon";
import { askUpdate } from "./Update";

export const DRAG_TYPE = "application/x-notenest-note";

interface RowProps {
  icon: ReactNode;
  name: string;
  count?: number;
  current: boolean;
  onClick: () => void;
  onMenu?: (x: number, y: number) => void;
  onDropNote?: (id: number) => void;
}

function Row({ icon, name, count, current, onClick, onMenu, onDropNote }: RowProps) {
  const [over, setOver] = useState(false);
  const takes = (e: DragEvent) => onDropNote !== undefined && e.dataTransfer.types.includes(DRAG_TYPE);
  return (
    <button className={`row${over ? " drop" : ""}`} type="button" aria-current={current || undefined} onClick={onClick}
      onContextMenu={onMenu && ((e: MouseEvent) => { e.preventDefault(); onMenu(e.clientX, e.clientY); })}
      onDragOver={(e) => { if (takes(e)) { e.preventDefault(); setOver(true); } }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => { setOver(false); if (takes(e)) { e.preventDefault(); onDropNote!(Number(e.dataTransfer.getData(DRAG_TYPE))); } }}>
      {icon}<span className="n">{name}</span>{count !== undefined && <span className="c">{count}</span>}
    </button>
  );
}

function Fold({ label, open, count, onToggle }: { label: string; open: boolean; count: number; onToggle: () => void }) {
  return (
    <button className="sht" type="button" aria-expanded={open} onClick={onToggle}>
      <Icon name="Chevron" size={13} />{label}{!open && <span className="c">{count}</span>}
    </button>
  );
}

/** What sync is doing, or when it last did. */
function SyncLine() {
  const { sync: status, account } = useStore();
  const { lastSyncAt, hasChanges } = account.sync;
  return (
    <div className="sync" role="status">
      {status === "syncing" && <><i className="spin" /><span>{t("syncing")}</span></>}
      {status === "synced" && <span>{t("synced")}</span>}
      {status === "failed" && <span>{t("sync_failed")} <button className="link" type="button" onClick={() => void sync({ retries: false })}>{t("retry")}</button></span>}
      {status === "idle" && (
        <>
          <span>{hasChanges ? t("sync_changes_waiting") : lastSyncAt ? t("sync_last_synced", syncAgo(lastSyncAt)) : ""}</span>
          <button className="ib" type="button" aria-label={t("sync_now")} title={`${t("sync_now")} (F5)`} onClick={() => void sync()}><Icon name="Restore" size={15} /></button>
        </>
      )}
    </div>
  );
}

export function Sidebar() {
  const state = useStore();
  const { folders, labels, settings, view, color } = state;
  const notes = allNotes(state);
  const live = notes.filter(isLive);
  const deleted = notes.filter((n) => n.deletedAt !== null).length;
  const list = view.t === "list" ? view : null;
  const plain = list !== null && !list.folder && !list.label && !list.priority;
  const show = (v: View, c = 0) => () => void go(v, c);

  const drop = (folderId: number) => (id: number) => {
    const note = notes.find((n) => n.id === id);
    if (note && note.folderId !== folderId) void moveNote(note, folderId);
  };

  return (
    <nav className="side">
      <div className="nrow">
        <button className="newn" type="button" onClick={newNote}><Icon name="Compose" />{t("new_note")}<kbd>Ctrl+N</kbd></button>
        <button className="srch" type="button" aria-label={t("search")} title={`${t("search")} (Ctrl+K)`} onClick={openSearch}><Icon name="Search" /></button>
      </div>
      <div className="side-s">
        <Row icon={<Icon name="Folder" />} name={t("all_notes")} count={live.length} current={plain && !color} onClick={show({ t: "list" })} />
        <div className="sh"><span>{t("folders")}</span><button className="ib" type="button" aria-label={t("new_folder")} title={`${t("new_folder")} (Ctrl+Shift+N)`} onClick={newFolder}><Icon name="NewFolder" size={16} /></button></div>
        {folders.map((f) => (
          <Row key={f.id} icon={<Icon name="Folder" />} name={folderName(f)} count={live.filter((n) => n.folderId === f.id).length} current={list?.folder === f.id}
            onClick={show({ t: "list", folder: f.id })} onMenu={(x, y) => folderMenu(f, x, y)} onDropNote={drop(f.id)} />
        ))}
        {canSync(state) && (
          <>
            <div className="gap" />
            <Row icon={<Icon name="Star" />} name={t("priority_sync")} count={live.filter((n) => n.priority).length} current={list?.priority === true} onClick={show({ t: "list", priority: true })} />
          </>
        )}
        <div className="sh">
          <Fold label={t("labels")} open={settings.labelsOpen} count={labels.length} onToggle={() => void setSetting("labelsOpen", !settings.labelsOpen)} />
          <button className="ib" type="button" aria-label={t("new_label")} title={t("new_label")} onClick={() => newLabel()}><Icon name="TagPlus" size={16} /></button>
        </div>
        {labels.filter((l) => settings.labelsOpen || list?.label === l.id).map((l) => (
          <Row key={l.id} icon={<Icon name="Tag" />} name={l.name} count={live.filter((n) => n.labels.includes(l.id)).length} current={list?.label === l.id}
            onClick={show({ t: "list", label: l.id })} onMenu={(x, y) => labelMenu(l, x, y)} />
        ))}
        {!labels.length && settings.labelsOpen && <p className="side-e">{t("no_labels_yet")}</p>}
        {settings.noteColors && (
          <>
            <div className="sh"><Fold label={t("colors")} open={settings.colorsOpen} count={NOTE_COLORS.length - 1} onToggle={() => void setSetting("colorsOpen", !settings.colorsOpen)} /></div>
            {NOTE_COLORS.map((name, i) => i > 0 && (settings.colorsOpen || (plain && color === i)) && (
              <Row key={name} icon={<i className="dot" style={{ background: `var(--nc${i})` }} />} name={colorName(i)} count={live.filter((n) => n.color === i).length}
                current={plain && color === i} onClick={show({ t: "list" }, i)} />
            ))}
          </>
        )}
      </div>
      <div className="side-f">
        {deleted > 0 && <Row icon={<Icon name="Delete" />} name={t("recently_deleted")} count={deleted} current={view.t === "deleted"} onClick={show({ t: "deleted" })} />}
        {canSync(state) && <SyncLine />}
        {state.update && <button className="row upd" type="button" onClick={() => askUpdate(state.update!)}><Icon name="Restore" /><span className="n">{t("update_to", state.update)}</span></button>}
        <Row icon={<Icon name="Settings" />} name={t("settings")} current={view.t === "settings"} onClick={show({ t: "settings" })} />
      </div>
    </nav>
  );
}
