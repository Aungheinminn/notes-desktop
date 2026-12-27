import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { api } from "../api";
import { t } from "../i18n";
import { beforeClose, checkForUpdate, useStore } from "../store";
import { DialogCard } from "./Dialog";
import { closeDialog, openDialog, toast } from "./overlay";

function UpdateDialog({ version }: { version: string }) {
  const [percent, setPercent] = useState<number | null>(null);
  useEffect(() => {
    const progress = listen<number>("update-progress", (e) => setPercent(e.payload));
    return () => void progress.then((stop) => stop());
  }, []);

  const install = async () => {
    // The installer closes the app without asking, so what was typed is saved first.
    if (!(await beforeClose())) return closeDialog();
    setPercent(0);
    await api.installUpdate().catch((e) => {
      console.error(e);
      closeDialog();
      toast(t("update_failed"));
    });
  };
  const busy = percent !== null;
  return (
    <DialogCard sticky={busy} title={t("update_title", version)} message={t("update_message")}
      actions={[{ label: t("update_later"), disabled: busy }, { label: t("update_now"), primary: true, keepOpen: true, disabled: busy, run: () => void install() }]}>
      {busy && <div role="status"><progress className="prog" max={100} value={percent} /><small className="sec">{t("update_downloading", percent)}</small></div>}
    </DialogCard>
  );
}

export const askUpdate = (version: string) => openDialog(<UpdateDialog version={version} />);

export function AboutSettings() {
  const update = useStore((s) => s.update);
  const [version, setVersion] = useState("");
  const [checking, setChecking] = useState(false);
  useEffect(() => { void getVersion().then(setVersion); }, []);

  const check = async () => {
    setChecking(true);
    try {
      if (!(await checkForUpdate())) toast(t("up_to_date"));
    } catch {
      toast(t("update_check_failed"));
    }
    setChecking(false);
  };
  return (
    <>
      <h3>{t("about")}</h3>
      <div className="sg">
        <div className="sr">
          <span className="l">{t("app_name")}<small>{t("version", version)}</small></span>
          {update ? <button className="btn pri" type="button" onClick={() => askUpdate(update)}>{t("update_to", update)}</button>
            : <button className="btn" type="button" disabled={checking} onClick={() => void check()}>{t(checking ? "checking_updates" : "check_updates")}</button>}
        </div>
      </div>
    </>
  );
}
