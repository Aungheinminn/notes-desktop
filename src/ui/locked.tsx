import { api, type HelloResult, type Note } from "../api";
import { t } from "../i18n";
import { closeVault, lockNote, refreshVault, showLocked, useStore } from "../store";
import { confirm, DialogCard } from "./Dialog";
import { askPin, openDialog, toast, type PinSpec } from "./overlay";

export const tell = (title: string, message: string) => openDialog(<DialogCard title={title} message={message} actions={[{ label: t("close"), primary: true }]} />);

/** Opens the vault with Windows Hello. Says why when it couldn't, except when the person called it off. */
async function withHello(then: () => void) {
  const result: HelloResult = await api.unlockWithHello().catch(() => "failed" as const);
  if (result === "ok") then();
  else if (result === "unavailable") tell(t("verify_title"), t("no_screen_lock"));
  else if (result === "failed") toast(t("phone_lock_failed"));
}

/** Windows Hello may only set a new PIN, never open the notes, while there is a PIN. */
function forgot(back: PinSpec): () => void {
  return () => void (async () => {
    const { hasDeviceCopy } = await refreshVault();
    if (!hasDeviceCopy) return tell(t("forgot_pin"), t("forgot_pin_unavailable"));
    await withHello(() => askPin({
      mode: "reset", title: back.title, notice: t("verified_with_phone_lock"), closed: () => void closeVault(),
      done: () => void (async () => {
        await refreshVault();
        if (back.mode === "change") return back.done();
        await closeVault();
        askPin({ ...back, notice: t("pin_changed_enter") });
      })(),
    }));
  })();
}

function ask(spec: PinSpec) {
  const full = { closed: () => void closeVault(), ...spec };
  askPin(spec.mode === "create" ? full : { ...full, forgot: forgot(full) });
}

/** A PIN that was just made is the only way in until Windows Hello has a copy too. */
export async function addHelloCopy() {
  if (!(await refreshVault()).hasDeviceCopy) await api.addHelloCopy().catch((e) => { console.error(e); });
  if (!(await refreshVault()).hasDeviceCopy) tell(t("forgot_pin"), t("forgot_pin_not_ready"));
}

/** Asks for the PIN, or Windows Hello without one, then runs `then` while the vault is open. */
export async function openVault(title: string, then: () => void) {
  const { hasPin } = await refreshVault();
  if (hasPin) ask({ mode: "unlock", title, done: then });
  else await withHello(then);
}

/** Ctrl+Shift+L. */
export async function openLocked() {
  if (useStore.getState().view.t === "locked") return;
  const { exists, hasPin } = await refreshVault();
  if (hasPin) ask({ mode: "unlock", title: "", done: () => void showLocked() });
  else if (exists) await withHello(() => void showLocked());
  else await showLocked();
}

/** The first note to be locked sets up the PIN on the way. */
export async function lockFrom(note: Note) {
  if ((await refreshVault()).exists) return lockNote(note);
  ask({
    mode: "create", title: t("lock_note"), done: () => void (async () => {
      await addHelloCopy();
      await lockNote(note);
      await closeVault();
    })(),
  });
}

export async function changePin() {
  const { exists, hasPin } = await refreshVault();
  const start = () => ask({
    mode: hasPin ? "change" : "create", title: t(hasPin ? "change_pin" : "set_up_pin"),
    done: () => void (async () => {
      await addHelloCopy();
      await closeVault();
      toast(t(hasPin ? "pin_changed" : "pin_created"));
    })(),
  });
  if (exists && !hasPin) await withHello(start);
  else start();
}

export function removePin() {
  confirm(t("remove_pin_title"), t("remove_pin_message"), t("remove"), () => ask({
    mode: "remove", title: t("remove_pin"), done: () => void (async () => {
      if (!(await refreshVault()).hasDeviceCopy) await api.addHelloCopy().catch(() => "failed");
      const removed = await api.removePin().catch(() => false);
      await refreshVault();
      await closeVault();
      if (removed) toast(t("pin_removed"));
      else tell(t("remove_pin"), t("remove_pin_needs_screen_lock"));
    })(),
  }));
}
