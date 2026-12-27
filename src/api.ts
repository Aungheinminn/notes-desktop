import { invoke } from "@tauri-apps/api/core";

export interface Folder { id: number; name: string }
export interface Label { id: number; name: string }

export interface Note {
  id: number;
  folderId: number;
  body: string;
  /** In lists, only filled for notes with colored text; `getNote` always has it. */
  doc: string | null;
  createdAt: number;
  updatedAt: number;
  pinned: boolean;
  deletedAt: number | null;
  color: number;
  priority: boolean;
  labels: number[];
}

/** Values are spelled the way the Android app syncs them. */
export interface Settings {
  theme: "SYSTEM" | "LIGHT" | "DARK";
  language: "SYSTEM" | "ENGLISH" | "BURMESE";
  sort: "EDITED" | "CREATED" | "TITLE";
  groupByDate: boolean;
  ruledLines: boolean;
  noteColors: boolean;
  textSize: "SMALL" | "MEDIUM" | "LARGE";
  pinnedCollapsed: boolean;
  labelsOpen: boolean;
  colorsOpen: boolean;
}

export const DEFAULT_SETTINGS: Settings = {
  theme: "SYSTEM", language: "SYSTEM", sort: "EDITED", groupByDate: true, ruledLines: false, noteColors: true, textSize: "MEDIUM",
  pinnedCollapsed: false, labelsOpen: true, colorsOpen: false,
};

export interface Snapshot { folders: Folder[]; labels: Label[]; notes: Note[]; settings: Partial<Settings> }

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  getNote: (id: number) => invoke<Note | null>("get_note", { id }),
  createNote: (note: Pick<Note, "folderId" | "body" | "doc" | "pinned" | "color" | "priority" | "labels">) => invoke<Note | null>("create_note", { note }),
  saveNote: (id: number, body: string, doc: string | null) => invoke<Note | null>("save_note", { id, body, doc }),
  discardNote: (id: number) => invoke<void>("discard_note", { id }),
  setPinned: (id: number, pinned: boolean) => invoke<void>("set_pinned", { id, pinned }),
  setColor: (id: number, color: number) => invoke<void>("set_color", { id, color }),
  moveNote: (id: number, folderId: number) => invoke<void>("move_note", { id, folderId }),
  setLabel: (id: number, labelId: number, on: boolean) => invoke<void>("set_label", { id, labelId, on }),
  deleteNote: (id: number) => invoke<void>("delete_note", { id }),
  restoreNote: (id: number) => invoke<void>("restore_note", { id }),
  deleteForever: (id: number) => invoke<void>("delete_forever", { id }),
  emptyDeleted: () => invoke<void>("empty_deleted"),
  purgeExpired: () => invoke<void>("purge_expired"),
  createFolder: (name: string) => invoke<number>("create_folder", { name }),
  renameFolder: (id: number, name: string) => invoke<void>("rename_folder", { id, name }),
  deleteFolder: (id: number) => invoke<void>("delete_folder", { id }),
  createLabel: (name: string) => invoke<number | null>("create_label", { name }),
  renameLabel: (id: number, name: string) => invoke<void>("rename_label", { id, name }),
  deleteLabel: (id: number) => invoke<void>("delete_label", { id }),
  setSetting: (key: string, value: unknown) => invoke<void>("set_setting", { key, value }),
  openLink: (url: string) => invoke<void>("open_link", { url }),
};
