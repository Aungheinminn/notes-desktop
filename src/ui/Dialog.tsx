import { useEffect, useRef, useState, type ReactNode } from "react";
import { t } from "../i18n";
import { closeDialog, openDialog } from "./overlay";

/** A native modal dialog, which keeps focus inside and the rest of the window out of reach. Without `onClose` only its own buttons close it. */
export function Modal({ className, label, onClose, children }: { className: string; label: string; onClose?: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { if (!ref.current!.open) ref.current!.showModal(); }, []);
  return (
    <dialog ref={ref} className={className} aria-label={label} onCancel={(e) => { e.preventDefault(); onClose?.(); }}
      // The browser closes it by itself on a second Escape.
      onClose={() => { if (onClose) onClose(); else ref.current?.showModal(); }}
      onMouseDown={(e) => { if (e.target === ref.current) onClose?.(); }}>
      {children}
    </dialog>
  );
}

interface Action { label: string; primary?: boolean; danger?: boolean; submit?: boolean; disabled?: boolean; keepOpen?: boolean; run?: () => void }

export function DialogCard({ title, message, actions, onSubmit, sticky, onDismiss, children }: { title: string; message?: string; actions: Action[]; onSubmit?: () => void; sticky?: boolean; onDismiss?: () => void; children?: ReactNode }) {
  return (
    <Modal className="dlg" label={title} onClose={sticky ? undefined : () => { closeDialog(); onDismiss?.(); }}>
      <form className="dc" onSubmit={(e) => { e.preventDefault(); onSubmit?.(); }}>
        <div className="in"><h2>{title}</h2>{message && <p>{message}</p>}{children}</div>
        <div className="ac">
          {actions.map((a, i) => (
            <button key={a.label} className={`btn${a.primary ? " pri" : ""}${a.danger ? " dan" : ""}`} type={a.submit ? "submit" : "button"} disabled={a.disabled}
              autoFocus={!children && i === actions.length - 1} onClick={a.submit ? undefined : () => { if (!a.keepOpen) closeDialog(); a.run?.(); }}>{a.label}</button>
          ))}
        </div>
      </form>
    </Modal>
  );
}

export const confirm = (title: string, message: string, action: string, run: () => void) =>
  openDialog(<DialogCard title={title} message={message} actions={[{ label: t("cancel") }, { label: action, danger: true, run }]} />);

interface NameSpec { title: string; action: string; placeholder: string; initial?: string; problem?: (name: string) => string | null; done: (name: string) => void }

function NameDialog({ title, action, placeholder, initial = "", problem, done }: NameSpec) {
  const [value, setValue] = useState(initial);
  const name = value.trim();
  const error = name ? problem?.(name) ?? "" : "";
  const submit = () => { if (name && !error) { closeDialog(); done(name); } };
  return (
    <DialogCard title={title} onSubmit={submit} actions={[{ label: t("cancel") }, { label: action, primary: true, submit: true, disabled: !name || !!error }]}>
      <div>
        <input type="text" className={error ? "bad" : ""} aria-label={placeholder} placeholder={placeholder} value={value} maxLength={60} autoComplete="off" autoFocus
          onFocus={(e) => e.target.select()} onChange={(e) => setValue(e.target.value)} />
        <div className="err" role="alert">{error}</div>
      </div>
    </DialogCard>
  );
}

export const askName = (spec: NameSpec) => openDialog(<NameDialog {...spec} />);
