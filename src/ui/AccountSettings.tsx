import { useEffect, useState } from "react";
import { api, type SignInResult } from "../api";
import { t } from "../i18n";
import { syncAgo } from "../lib/notes";
import { deleteAccount, requestSync, setSyncOn, signIn, signOut, useStore } from "../store";
import { confirm, DialogCard } from "./Dialog";
import { Icon } from "./Icon";
import { closeDialog, openDialog, toast } from "./overlay";

/** What is waiting on Google or the server. */
type Busy = "signIn" | "request" | "delete" | null;

const COUNTDOWN = 5;

function DeleteDialog({ onDelete }: { onDelete: () => void }) {
  const [left, setLeft] = useState(COUNTDOWN);
  useEffect(() => {
    const timer = setInterval(() => setLeft((n) => Math.max(0, n - 1)), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <DialogCard title={t("delete_account_title")} message={t("delete_account_message_now")}
      actions={[{ label: t("cancel") }, { label: left ? t("delete_countdown", left) : t("delete"), danger: true, disabled: left > 0, run: () => { closeDialog(); onDelete(); } }]} />
  );
}

/** Keeps "5 min ago" moving while Settings stays open. */
function useTick(ms: number) {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), ms);
    return () => clearInterval(timer);
  }, [ms]);
}

export function AccountSettings() {
  const { account, settings } = useStore();
  const [busy, setBusy] = useState<Busy>(null);
  useTick(30_000);

  const start = async (what: "signIn" | "request") => {
    if (!account.configured) return toast(t("sign_in_not_set_up"));
    setBusy(what);
    const problem = await (what === "signIn" ? signIn() : requestSync());
    setBusy(null);
    if (!problem) return;
    const text: Record<Exclude<SignInResult, "ok" | "cancelled">, string> = {
      googleFailed: t("sign_in_google_failed"), notSetUp: t("sign_in_not_set_up"), otherAccount: t("sync_request_other_account"),
      serverFailed: t(what === "signIn" ? "sign_in_failed" : "sync_request_failed"),
    };
    toast(text[problem as keyof typeof text], t("retry"), () => void start(what));
  };
  const remove = async () => {
    setBusy("delete");
    const gone = await deleteAccount();
    setBusy(null);
    if (gone) toast(t("account_deleted"));
    else toast(t("delete_account_failed"), t("retry"), () => void remove());
  };

  const waiting = (label: string) => (
    <div className="sr">
      <span className="gm">G</span><span className="l">{label}<small>{t("browser_wait")}</small></span><i className="spin" />
      <button className="btn" type="button" onClick={() => void api.cancelSignIn()}>{t("cancel")}</button>
    </div>
  );

  if (!account.signedIn) {
    return (
      <>
        <h3>{t("account")}</h3>
        <div className="sg">
          {busy === "signIn" ? waiting(t("signing_in")) : (
            <button className="sr" type="button" onClick={() => void start("signIn")}><span className="gm">G</span><span className="l">{t("sign_in_with_google")}</span><Icon name="Chevron" size={15} /></button>
          )}
        </div>
        <p className="fn">{t("sign_in_footnote_now")}</p>
      </>
    );
  }

  const name = account.name ?? account.email ?? "";
  const { lastSyncAt, hasChanges } = account.sync;
  const status = !settings.syncOn ? t("sync_off_footnote") : hasChanges ? t("sync_changes_waiting") : lastSyncAt ? t("sync_last_synced", syncAgo(lastSyncAt)) : "";
  return (
    <>
      <h3>{t("account")}</h3>
      <div className="sg">
        <div className="sr"><span className="av">{[...name][0]?.toUpperCase()}</span><span className="l">{name}{account.email && account.name && <small>{account.email}</small>}</span></div>
        <button className="sr" type="button" disabled={busy !== null} onClick={() => confirm(t("sign_out_title"), t("sign_out_message_now"), t("sign_out"), () => void signOut())}><span className="l red">{t("sign_out")}</span></button>
        {account.hasServerAccount && (
          <button className="sr" type="button" disabled={busy !== null} onClick={() => openDialog(<DeleteDialog onDelete={() => void remove()} />)}><span className="l red">{t("delete_account")}</span>{busy === "delete" && <i className="spin" />}</button>
        )}
      </div>
      {account.canAsk && (
        <>
          <h3>{t("sync_section")}</h3>
          <div className="sg">
            {account.access === "none" && (busy === "request" ? waiting(t("sync_request")) : (
              <button className="sr" type="button" disabled={busy !== null} onClick={() => void start("request")}><span className="l" style={{ color: "var(--accent)" }}>{t("sync_request")}</span><Icon name="Chevron" size={15} /></button>
            ))}
            {account.access === "requested" && <div className="sr"><span className="l">{t("sync_requested")}</span></div>}
            {account.access === "blocked" && <div className="sr"><span className="l">{t("sync_blocked")}</span></div>}
            {account.access === "approved" && (
              <button className="sr" type="button" role="switch" aria-checked={settings.syncOn} disabled={busy !== null} onClick={() => void setSyncOn(!settings.syncOn)}><span className="l">{t("sync_switch")}</span><i className="sw" /></button>
            )}
          </div>
          <p className="fn">{account.access === "none" ? t("sync_request_footnote") : account.access === "requested" ? t("sync_requested_footnote") : account.access === "blocked" ? t("sync_blocked_footnote") : status}</p>
        </>
      )}
    </>
  );
}
