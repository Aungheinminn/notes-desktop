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
  /** In hundredths of a kyat; 0 is no budget. */
  budget: number;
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
  /** Whether this PC syncs, once the account may. */
  syncOn: boolean;
  autoBackup: "OFF" | "DAILY" | "EVERY_3_DAYS" | "WEEKLY";
  /** The wallet in Kashy an expense was last added to. */
  kashyWallet: string;
}

export const DEFAULT_SETTINGS: Settings = {
  theme: "SYSTEM", language: "SYSTEM", sort: "EDITED", groupByDate: true, ruledLines: false, noteColors: true, textSize: "MEDIUM",
  pinnedCollapsed: false, labelsOpen: true, colorsOpen: false, syncOn: true, autoBackup: "DAILY", kashyWallet: "",
};

export interface Snapshot { folders: Folder[]; labels: Label[]; notes: Note[]; settings: Partial<Settings> }

export type PinCheck = { kind: "right" } | { kind: "wrong"; triesLeft: number } | { kind: "outOfTries" };
export interface VaultStatus { exists: boolean; hasPin: boolean; triesLeft: number; hasDeviceCopy: boolean }
export type HelloResult = "ok" | "unavailable" | "cancelled" | "failed";

/** Decided on the server, by hand; the app can only ask. */
export type SyncAccess = "none" | "requested" | "approved" | "blocked";
export interface Account {
  /** False in a build without a Google client. */
  configured: boolean;
  canAsk: boolean;
  signedIn: boolean;
  name: string | null;
  email: string | null;
  access: SyncAccess;
  hasServerAccount: boolean;
  sync: { lastSyncAt: number | null; hasChanges: boolean };
}
export type SignInResult = "ok" | "cancelled" | "googleFailed" | "serverFailed" | "otherAccount" | "notSetUp";
export type SyncOutcome = "done" | "retry" | "failed" | "signedOut" | "off" | "stopped";
export interface DriveStatus {
  lastBackupAt: number | null;
  lastLockedBackupAt: number | null;
  autoPaused: boolean;
  lockedChanges: "noLockedNotes" | "changed" | "unchanged";
}
export type DriveAccess = "ok" | "cancelled" | "failed" | "offline" | "otherAccount" | "signedOut";
export type DriveTask = { kind: "backUp" | "backUpLocked" | "createRecoveryKey" | "resetKey" } | { kind: "restore"; mode: "merge" | "replace" };
export interface Merged { added: number; updated: number; conflicts: number }
export type DriveReply =
  | { kind: "backedUp"; copyFailed: boolean; lockedSame: boolean; upToDate: boolean; fromDrive: Merged | null }
  | { kind: "lockedBackedUp"; upToDate: boolean }
  | { kind: "restored"; summary: Merged }
  | { kind: "noBackup" | "needsRecoveryKey" | "needsKeyFromDrive" | "keyMissing" }
  | { kind: "newKey"; code: string }
  | { kind: "failed"; reason: "offline" | "access" | "unreadable" | "vaultClosed" | "signedOut" | "other" };
/** A kyat wallet in Kashy. */
export interface KashyWallet { uid: string; name: string; selected: boolean }
/** An expense of a note, in Kashy. The amount is in hundredths of a kyat. */
export interface Payment { uid: string; name: string; amount: number; walletUid: string; timestamp: number }
/** Payments come oldest first. */
export interface Spending { wallets: KashyWallet[]; payments: Payment[] }
interface Page { title: string; done: string; cancelled: string }

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  getNote: (id: number) => invoke<Note | null>("get_note", { id }),
  createNote: (note: Pick<Note, "folderId" | "body" | "doc" | "pinned" | "color" | "priority" | "budget" | "locked" | "labels">) => invoke<Note | null>("create_note", { note }),
  /** `seen` is the `updatedAt` of the text the edit started from. */
  saveNote: (id: number, body: string, doc: string | null, seen: number | null) => invoke<Note | null>("save_note", { id, body, doc, seen }),
  discardNote: (id: number) => invoke<void>("discard_note", { id }),
  setPinned: (id: number, pinned: boolean) => invoke<void>("set_pinned", { id, pinned }),
  setPriority: (id: number, priority: boolean) => invoke<void>("set_priority", { id, priority }),
  setBudget: (id: number, budget: number) => invoke<void>("set_budget", { id, budget }),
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
  account: () => invoke<Account>("account"),
  signIn: (page: Page) => invoke<SignInResult>("sign_in", { page }),
  requestSync: (page: Page) => invoke<SignInResult>("request_sync", { page }),
  cancelSignIn: () => invoke<void>("cancel_sign_in"),
  refreshAccount: () => invoke<void>("refresh_account"),
  signOut: () => invoke<void>("sign_out"),
  deleteAccount: () => invoke<boolean>("delete_account"),
  stopSync: () => invoke<void>("stop_sync"),
  sync: () => invoke<SyncOutcome>("sync"),
  driveAccess: (page: Page) => invoke<DriveAccess>("drive_access", { page }),
  driveStatus: () => invoke<DriveStatus>("drive_status"),
  driveTask: (task: DriveTask) => invoke<DriveReply>("drive_task", { task }),
  driveHoldKeys: () => invoke<boolean>("drive_hold_keys"),
  driveCheckCode: (code: string) => invoke<boolean | null>("drive_check_code", { code }),
  driveAdopt: (code: string, pin: string | null) => invoke<"done" | "wrongKey" | "vaultClosed">("drive_adopt", { code, pin }),
  driveAuto: () => invoke<"done" | "retry" | "paused" | "skipped">("drive_auto"),
  copySecret: (text: string) => invoke<number | null>("copy_secret", { text }),
  clearClipboard: (copied: number) => invoke<void>("clear_clipboard", { copied }),
  /** `kashy` is null when there is no Kashy that can take expenses. */
  kashySpending: (id: number | null) => invoke<{ kashy: Spending | null }>("kashy_spending", { id }),
  /** Without a `uid` it is a new expense, made now. */
  kashySave: (id: number, payment: { uid: string | null; name: string; amount: number; walletUid: string; timestamp: number | null }) => invoke<void>("kashy_save", { id, payment }),
  kashyDelete: (uid: string) => invoke<void>("kashy_delete", { uid }),
  /** Gives the note's payments its current title, or none while it is locked. */
  kashyNameNote: (id: number) => invoke<void>("kashy_name_note", { id }),
  kashyHideLocked: () => invoke<void>("kashy_hide_locked"),
  checkUpdate: () => invoke<{ version: string } | null>("check_update"),
  /** Names the task on the app's taskbar and Start menu. */
  setNewNoteTask: (title: string) => invoke<void>("set_new_note_task", { title }),
  /** Whether that task was chosen since this was last asked. */
  takeNewNote: () => invoke<boolean>("take_new_note"),
  installUpdate: () => invoke<void>("install_update"),
  openLink: (url: string) => invoke<void>("open_link", { url }),
};
