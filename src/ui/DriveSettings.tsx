import { useEffect, type ReactNode } from "react";
import { api } from "../api";
import { t } from "../i18n";
import { syncAgo } from "../lib/notes";
import { refreshDrive, useStore } from "../store";
import { askNewRecoveryKey, askResetKey, askRestore, run } from "./drive";
import { Icon } from "./Icon";
import { Dropdown } from "./Settings";

function Row({ label, hint, busy, danger, more, disabled, onClick }: { label: string; hint?: string; busy?: boolean; danger?: boolean; more?: boolean; disabled: boolean; onClick: () => void }) {
  return (
    <button className="sr" type="button" disabled={disabled} onClick={onClick}>
      <span className={`l${danger && !disabled ? " red" : ""}`}>{label}{hint && <small>{hint}</small>}</span>
      {busy ? <i className="spin" /> : more && <Icon name="Chevron" size={15} />}
    </button>
  );
}

/** Every row is off unless signed in, as on Android. */
export function DriveSettings() {
  const { account, drive, driveBusy, vault, settings } = useStore();
  useEffect(() => { void refreshDrive(); }, [account.signedIn]);

  const signedIn = account.signedIn && account.email !== null;
  const off = !signedIn || driveBusy !== null;
  const locked = drive?.lockedChanges ?? "noLockedNotes";
  const unchanged = signedIn && driveBusy?.row !== "locked" && locked === "unchanged";
  const last = signedIn ? drive?.lastBackupAt : null;
  // The same time as the full backup means they went together, which the first line already says.
  const lastLocked = signedIn && drive?.lastLockedBackupAt !== last ? drive?.lastLockedBackupAt : null;
  const notes: ReactNode[] = [
    last && t("drive_last_backup", syncAgo(last)), lastLocked && t("drive_last_locked_backup", syncAgo(lastLocked)), !signedIn && t("drive_signed_out_footnote"),
  ].filter(Boolean);

  return (
    <>
      <h3>{t("drive_section")}</h3>
      <div className="sg">
        {driveBusy?.browser && (
          <div className="sr">
            <span className="gm">G</span><span className="l">{t("drive_section")}<small>{t("browser_drive")}</small></span><i className="spin" />
            <button className="btn" type="button" onClick={() => void api.cancelSignIn()}>{t("cancel")}</button>
          </div>
        )}
        <Row label={t(driveBusy?.row === "all" ? "drive_working" : "drive_back_up")} busy={driveBusy?.row === "all"} disabled={off} onClick={() => void run({ kind: "backUp" })} />
        {locked !== "noLockedNotes" && (
          <Row label={t(driveBusy?.row === "locked" ? "drive_working" : "drive_back_up_locked")} busy={driveBusy?.row === "locked"} hint={unchanged ? t("drive_locked_no_changes") : undefined}
            disabled={off || unchanged} onClick={() => void run({ kind: "backUpLocked" })} />
        )}
        <Row label={t("drive_restore")} more disabled={off} onClick={askRestore} />
        {vault.exists && <Row label={t("drive_new_recovery_key")} disabled={off} onClick={askNewRecoveryKey} />}
        {vault.exists && <Row label={t("drive_reset_key")} danger disabled={off} onClick={askResetKey} />}
      </div>
      {notes.length > 0 && <p className="fn">{notes.join("\n")}</p>}
      {signedIn && (
        <div className="sg" style={{ marginTop: 12 }}>
          <Dropdown setting="autoBackup" label={t("auto_backup")} hint={t(drive?.autoPaused && settings.autoBackup !== "OFF" ? "auto_backup_paused" : "auto_backup_footnote")}
            choices={[["OFF", t("auto_backup_off")], ["DAILY", t("auto_backup_daily")], ["EVERY_3_DAYS", t("auto_backup_every_3_days")], ["WEEKLY", t("auto_backup_weekly")]]} />
        </div>
      )}
    </>
  );
}
