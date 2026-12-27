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
  /** Sealed on disk; its text is only here while locked notes are open. */
  locked: boolean;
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

export type PinCheck = { kind: "right" } | { kind: "wrong"; triesLeft: number } | { kind: "outOfTries" };
export interface VaultStatus { exists: boolean; hasPin: boolean; triesLeft: number; hasDeviceCopy: boolean }
export type HelloResult = "ok" | "unavailable" | "cancelled" | "failed";

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  getNote: (id: number) => invoke<Note | null>("get_note", { id }),
  createNote: (note: Pick<Note, "folderId" | "body" | "doc" | "pinned" | "color" | "priority" | "locked" | "labels">) => invoke<Note | null>("create_note", { note }),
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
  lockedNotes: () => invoke<Note[]>("locked_notes"),
  lockNote: (id: number) => invoke<Note | null>("lock_note", { id }),
  undoLock: (id: number, body: string, doc: string | null) => invoke<void>("undo_lock", { id, body, doc }),
  unlockNote: (id: number) => invoke<void>("unlock_note", { id }),
  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  unlockWithPin: (pin: string) => invoke<PinCheck>("unlock_with_pin", { pin }),
  savePin: (pin: string) => invoke<void>("save_pin", { pin }),
  removePin: () => invoke<boolean>("remove_pin"),
  closeVault: () => invoke<void>("close_vault"),
  unlockWithHello: () => invoke<HelloResult>("unlock_with_hello"),
  addHelloCopy: () => invoke<HelloResult>("add_hello_copy"),
  openLink: (url: string) => invoke<void>("open_link", { url }),
};
