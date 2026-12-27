import { listen } from "@tauri-apps/api/event";
import { useState } from "react";
import { api, type DriveAccess, type DriveReply, type DriveTask } from "../api";
import { t } from "../i18n";
import { browserPage, closeVault, flush, refreshDrive, refreshVault, takeChanges, useStore } from "../store";
import { confirm, DialogCard } from "./Dialog";
import { addHelloCopy, openVault, tell } from "./locked";
import { askPin, closeDialog, openDialog, toast } from "./overlay";

/** Nothing about Drive works without a signed-in account. */
export const canUseDrive = () => { const { account } = useStore.getState(); return account.signedIn && account.email !== null; };

const setBusy = (driveBusy: ReturnType<typeof useStore.getState>["driveBusy"]) => useStore.setState({ driveBusy });
void listen("drive-browser", () => {
  const { driveBusy } = useStore.getState();
  if (driveBusy) setBusy({ ...driveBusy, browser: true });
});

const ACCESS_PROBLEM: Record<Exclude<DriveAccess, "ok" | "cancelled" | "signedOut">, () => string> = {
  failed: () => t("drive_access_failed"), offline: () => t("drive_offline"), otherAccount: () => t("sync_request_other_account"),
};

/** Gets access, asking in the browser if Google wants that, then runs `work`. Null when it didn't get that far. */
async function withAccess<T>(row: "all" | "locked", work: () => Promise<T>): Promise<T | null> {
  if (!canUseDrive() || useStore.getState().driveBusy) return null;
  setBusy({ row, browser: false });
  try {
    const access = await api.driveAccess(browserPage()).catch(() => "failed" as const);
    if (access !== "ok") {
      // The vault is closed again, so this drops keys that were waiting for the work.
      void api.driveHoldKeys();
      if (access !== "cancelled" && access !== "signedOut") toast(ACCESS_PROBLEM[access]());
      return null;
    }
    setBusy({ row, browser: false });
    return await work();
  } finally {
    setBusy(null);
  }
}

/** `next` is what to carry on with once a recovery key has been made or entered. */
export async function run(task: DriveTask, next: DriveTask | null = task) {
  if (!(await flush())) return;
  const reply = await withAccess(task.kind === "backUpLocked" ? "locked" : "all", () => api.driveTask(task).catch((): DriveReply => ({ kind: "failed", reason: "other" })));
  if (!reply) return;
  await takeChanges();
  await refreshDrive();
  // Signed out while it ran.
  if (canUseDrive()) handle(reply, next);
}

function handle(reply: DriveReply, next: DriveTask | null) {
  switch (reply.kind) {
    case "backedUp": {
      const m = reply.fromDrive;
      return toast(
        reply.copyFailed ? t("drive_backed_up_copy_failed")
          : m?.conflicts ? t("drive_backed_up_merged_conflicts", m.added, m.updated, m.conflicts)
          : m ? t("drive_backed_up_merged", m.added, m.updated)
          : reply.upToDate ? t("drive_up_to_date")
          : t(reply.lockedSame ? "drive_backed_up_locked_same" : "drive_backed_up"));
    }
    case "lockedBackedUp": return toast(t(reply.upToDate ? "drive_up_to_date" : "drive_locked_backed_up"));
    case "restored": {
      const { added, updated, conflicts } = reply.summary;
      return toast(conflicts ? t("drive_restored_conflicts", added, updated, conflicts) : t("drive_restored", added, updated));
    }
    case "noBackup": return toast(t("drive_no_backup"));
    case "keyMissing": return toast(t("drive_key_missing"));
    case "needsRecoveryKey": return explainRecoveryKey(next);
    case "needsKeyFromDrive": return openDialog(<EnterKey next={next} />, true);
    case "newKey": return openDialog(<ShowKey code={reply.code} next={next} />, true);
    case "failed":
      if (reply.reason === "signedOut") return;
      return toast(t(({ offline: "drive_offline", access: "drive_access_failed", unreadable: "drive_unreadable", vaultClosed: "drive_vault_closed", other: "action_failed" } as const)[reply.reason]));
  }
}

/** Opens the vault, takes its keys and closes it again before `then`. */
const withKeys = (then: () => void) => openVault(t("drive_section"), () => void (async () => {
  const held = await api.driveHoldKeys();
  await closeVault();
  if (held) then();
  else toast(t("drive_vault_closed"));
})());

function explainRecoveryKey(next: DriveTask | null) {
  openDialog(
    <DialogCard title={t("recovery_key_intro_title")} message={t("recovery_key_intro_message")}
      actions={[{ label: t("cancel") }, { label: t("drive_continue"), primary: true, run: () => void withKeys(() => void run({ kind: "createRecoveryKey" }, next)) }]} />,
  );
}

export const askNewRecoveryKey = () => openDialog(
  <DialogCard title={t("new_recovery_key_title")} message={t("new_recovery_key_message")}
    actions={[{ label: t("cancel") }, { label: t("drive_continue"), primary: true, run: () => void withKeys(() => void run({ kind: "createRecoveryKey" }, null)) }]} />,
);

/** A backup follows straight after the new recovery key is saved, so Drive's is sealed for the new keys too. */
export const askResetKey = () => confirm(t("reset_key_title"), t("reset_key_message"), t("reset_key_confirm"), () => void withKeys(() => void (async () => {
  const hadCopy = useStore.getState().vault.hasDeviceCopy;
  await run({ kind: "resetKey" }, { kind: "backUp" });
  const { hasPin, hasDeviceCopy } = await refreshVault();
  if (hadCopy && hasPin && !hasDeviceCopy) toast(t("forgot_pin_not_ready"));
})()));

export const askRestore = () => openDialog(
  <DialogCard title={t("restore_title")} message={t("restore_message")}
    actions={[
      { label: t("cancel") },
      { label: t("restore_replace"), danger: true, run: () => confirm(t("replace_title"), t("replace_message"), t("restore_replace"), () => void run({ kind: "restore", mode: "replace" })) },
      { label: t("restore_merge"), primary: true, run: () => void run({ kind: "restore", mode: "merge" }) },
    ]} />,
);

const CLIPBOARD_MS = 60_000;

/** Shown once, so it can't be closed by accident. */
function ShowKey({ code, next }: { code: string; next: DriveTask | null }) {
  const [copied, setCopied] = useState<number | null>(null);
  const copy = async () => {
    const at = await api.copySecret(code).catch(() => null);
    if (at === null) return toast(t("action_failed"));
    setCopied(at);
    toast(t("copied"));
    setTimeout(() => void api.clearClipboard(at), CLIPBOARD_MS);
  };
  const saved = () => {
    if (copied !== null) void api.clearClipboard(copied);
    if (next) void run(next);
    else toast(t("drive_new_recovery_key_made"));
  };
  return (
    <DialogCard sticky title={t("recovery_key_title")} message={t("recovery_key_message")}
      actions={[{ label: t(copied === null ? "copy" : "copied"), keepOpen: true, run: () => void copy() }, { label: t("recovery_key_saved"), primary: true, run: saved }]}>
      <div className="key">{code}</div>
    </DialogCard>
  );
}

function EnterKey({ next }: { next: DriveTask | null }) {
  const [code, setCode] = useState("");
  const [wrong, setWrong] = useState(false);
  const [busy, setBusy] = useState(false);

  const carryOn = () => {
    if (next) void run(next);
    else toast(t("drive_key_adopted"));
  };
  const adopt = async (pin: string | null) => {
    const result = await api.driveAdopt(code, pin);
    await refreshVault();
    if (result !== "done") throw new Error(result);
  };
  const failed = (e: unknown) => { console.error(e); tell(t("enter_recovery_key_title"), t("drive_key_damaged")); };

  const submit = async () => {
    if (!code.trim() || busy) return;
    setBusy(true);
    const right = await api.driveCheckCode(code).catch(() => null);
    setBusy(false);
    if (right === false) return setWrong(true);
    closeDialog();
    if (right === null) return failed("damaged key file");
    if ((await refreshVault()).exists) return withKeys(() => void adopt(null).then(carryOn, failed));
    // Without a PIN nothing could open the notes later, so it is made in the same step.
    askPin({
      mode: "create", title: t("set_up_pin"), save: (pin) => adopt(pin),
      done: () => void (async () => {
        await addHelloCopy();
        await closeVault();
        carryOn();
      })(),
    });
  };

  return (
    <DialogCard title={t("enter_recovery_key_title")} message={t("enter_recovery_key_message")} onSubmit={() => void submit()}
      actions={[{ label: t("cancel") }, { label: t("drive_continue"), primary: true, submit: true, disabled: !code.trim() || busy }]}>
      <div>
        <input type="text" className={`mono${wrong ? " bad" : ""}`} aria-label={t("recovery_key_title")} placeholder={t("recovery_key_hint")} value={code} autoComplete="off" spellCheck={false} autoFocus
          onChange={(e) => { setCode(e.target.value); setWrong(false); }} />
        <div className="err" role="alert">{wrong ? t("recovery_key_wrong") : ""}</div>
      </div>
    </DialogCard>
  );
}
