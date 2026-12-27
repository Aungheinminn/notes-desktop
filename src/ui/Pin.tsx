import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { t, tn } from "../i18n";
import { useStore } from "../store";
import { Icon } from "./Icon";
import { closePin, toast, type PinSpec } from "./overlay";

type Step = "current" | "new" | "confirm";
const STEPS: Record<PinSpec["mode"], Step[]> = {
  unlock: ["current"], remove: ["current"], create: ["new", "confirm"], reset: ["new", "confirm"], change: ["current", "new", "confirm"],
};
const LENGTH = 4;
/** Long enough to see the last box fill before it clears. */
const FILLED_MS = 150;

/** Always dark, whatever the theme, as on the phone. */
export function Pin({ spec }: { spec: PinSpec }) {
  const { mode, title, notice, done, save = api.savePin, forgot, closed } = spec;
  const steps = STEPS[mode];
  const [at, setAt] = useState(0);
  const [digits, setDigits] = useState("");
  const [first, setFirst] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const triesLeft = useStore((s) => s.vault.triesLeft);
  const [out, setOut] = useState(steps[0] === "current" && triesLeft === 0);
  const input = useRef<HTMLInputElement>(null);
  const step = steps[at];
  useEffect(() => { if (!busy) input.current?.focus(); }, [busy, at]);

  const close = () => { closePin(); closed?.(); };
  const next = () => { setAt(at + 1); setError(""); };

  const submit = async (pin: string) => {
    if (step === "current") {
      const check = await api.unlockWithPin(pin);
      if (check.kind === "outOfTries") setOut(true);
      else if (check.kind === "wrong") setError(tn("wrong_pin", check.triesLeft));
      else if (at + 1 < steps.length) next();
      else { closePin(); done(); }
    } else if (step === "new") {
      setFirst(pin);
      next();
    } else if (pin !== first) {
      setAt(steps.indexOf("new"));
      setError(t("pins_no_match"));
    } else {
      await save(pin);
      closePin();
      done();
    }
  };
  const type = async (value: string) => {
    if (busy || out) return;
    const pin = value.replace(/\D/g, "").slice(0, LENGTH);
    setDigits(pin);
    if (pin) setError("");
    if (pin.length < LENGTH) return;
    setBusy(true);
    await new Promise((resolve) => setTimeout(resolve, FILLED_MS));
    await submit(pin).catch((e) => { console.error(e); toast(t("action_failed")); });
    setDigits("");
    setBusy(false);
  };

  const heading = step === "new" ? t("new_pin") : step === "confirm" ? t("confirm_pin") : t(mode === "unlock" ? "locked_notes" : "current_pin");
  const sub = step === "new" ? t("new_pin_sub") : step === "confirm" ? t("confirm_pin_sub")
    : t(mode === "unlock" ? "enter_pin_to_see" : mode === "remove" ? "current_pin_remove_sub" : "current_pin_change_sub");
  const stepName = (s: Step) => t(s === "current" ? "step_current" : s === "confirm" ? "step_confirm" : mode === "change" ? "step_new" : "step_create");
  const good = !error && !out && at === 0 ? notice : undefined;

  return (
    <div className="pin" role="dialog" aria-modal="true" aria-label={heading} onKeyDown={(e) => { if (e.key === "Escape") close(); }}>
      <div className="ph"><button className="ib" type="button" aria-label={t("close")} onClick={close}><Icon name="Close" /></button><b>{title}</b></div>
      {steps.length > 1 && <div className="st">{steps.map((s, i) => <span key={s} className={i <= at ? "on" : ""}>{stepName(s)}</span>)}</div>}
      <div className="bg"><Icon name={step === "current" ? "Lock" : "Key"} size={28} /></div>
      <h2>{heading}</h2>
      <p>{sub}</p>
      <label className={`${error && !digits ? "bad" : ""}${out ? " out" : ""}`}>
        <input ref={input} type="password" inputMode="numeric" autoComplete="off" aria-label={t("type_pin")} disabled={out} value={digits} onChange={(e) => void type(e.target.value)} />
        {Array.from({ length: LENGTH }, (_, i) => <i key={i} className={`${i < digits.length ? "f" : ""} ${i === digits.length ? "cur" : ""}`} />)}
      </label>
      <div className={`m${good ? " ok" : ""}`} role="alert">{out ? <><Icon name="Lock" size={15} />{t("out_of_tries")}</> : error || good}</div>
      {step === "current" && forgot && <button className="fg" type="button" onClick={forgot}>{t("forgot_pin")}</button>}
    </div>
  );
}
