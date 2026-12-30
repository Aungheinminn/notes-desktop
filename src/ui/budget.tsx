import type { EditorState, Transaction } from "@tiptap/pm/state";
import { useEditorState, type Editor } from "@tiptap/react";
import { useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { api, type KashyWallet, type Note, type Payment } from "../api";
import { cleanPaymentName, itemAtCaret, itemPays, renamePaidItem, tickPaidItem, writeBudgetLine, type Item } from "../editor/budget";
import { t, tn } from "../i18n";
import { readKashy, useKashy, type KashyState } from "../kashy";
import { budgetTotals, formatKyat, groupedCaret, groupKyat, parseKyat } from "../lib/kyat";
import { DRAFT_ID, openedNote, savedId, setBudget, setSetting, useStore, type Session } from "../store";
import { DialogCard } from "./Dialog";
import { Icon } from "./Icon";
import { closeDialog, closeMenu, DialogMenu, MenuItem, openDialog, openMenu, toast, under, useOverlay } from "./overlay";

const GET_KASHY = "https://github.com/Aungheinminn/kashy-desktop/releases/latest";

/** The editor on screen. A sync can replace it while a dialog is open. */
let open: { editor: Editor; touched: { current: boolean } } | null = null;

export function useBudgetEditor(editor: Editor, touched: { current: boolean }) {
  useEffect(() => {
    const mine = { editor, touched };
    open = mine;
    return () => { if (open === mine) open = null; };
  }, [editor, touched]);
}

const isSameStay = (stay: Session) => {
  const now = useStore.getState().session;
  return now !== null && (now.key === stay.key || (stay.noteId !== DRAFT_ID && now.noteId === stay.noteId));
};

/** Changes the note's text, unless another note was opened meanwhile. */
function edit(stay: Session, work: (state: EditorState) => Transaction | null) {
  if (!open || open.editor.isDestroyed || !isSameStay(stay)) return;
  const tr = work(open.editor.state);
  if (tr) open.editor.view.dispatch(tr);
}

/** Once the dialog is gone: until then nothing outside it takes the focus. */
const backToNote = () => setTimeout(() => {
  if (useOverlay.getState().dialog) return;
  if (open?.touched.current && !open.editor.isDestroyed) open.editor.view.focus();
  else document.querySelector<HTMLElement>("[data-budget]")?.focus();
});

const useNoteKashy = (note: Note): KashyState | null => useKashy((k) => (k.noteId === note.id ? k.state : null));
const leftText = (left: number) => (left < 0 ? t("budget_over", formatKyat(-left)) : t("budget_left", formatKyat(left)));
const nameOf = (payment: Payment) => payment.name || t("expense");

/* ---------- in the note ---------- */

const ITEM_HEIGHT = 26;
/** Room to the right of the items for the widest of `amounts`, in pixels: a digit takes up to 8. */
const roomFor = (amounts: string[]) => Math.max(96, ...amounts.map((a) => a.length * 8 + 30));

/** The note's text, with the items' controls laid over its right edge. They are beside the editor, never in it. */
export function BudgetedText({ editor, note, children }: { editor: Editor; note: Note; children: ReactNode }) {
  const kashy = useNoteKashy(note);
  const payments = note.budget && !note.locked && note.deletedAt === null && kashy?.t === "ready" ? kashy.payments : null;
  const doc = useEditorState({ editor, selector: ({ editor: e }) => e.state.doc, equalityFn: Object.is });
  const pays = useMemo(() => (payments ? itemPays(doc, payments) : []), [doc, payments]);
  const amounts = pays.map(({ paid }) => (paid.length ? formatKyat(paid.reduce((sum, p) => sum + p.amount, 0)) : ""));
  const box = useRef<HTMLDivElement>(null);
  const [tops, setTops] = useState<number[]>([]);

  useLayoutEffect(() => {
    if (!pays.length) return;
    const place = () => {
      const start = box.current!.getBoundingClientRect().top;
      setTops(pays.map(({ pos }) => {
        const line = editor.view.nodeDOM(pos);
        if (!(line instanceof HTMLElement)) return 0;
        return line.getBoundingClientRect().top - start + (parseFloat(getComputedStyle(line).lineHeight) - ITEM_HEIGHT) / 2;
      }));
    };
    place();
    const resized = new ResizeObserver(place);
    resized.observe(editor.view.dom);
    return () => resized.disconnect();
  }, [editor, pays]);

  const openItem = ({ pos, name, paid }: (typeof pays)[number]) => {
    if (paid.length > 1) openDialog(<PaymentsDialog note={note} />);
    else openDialog(<ExpenseDialog payment={paid[0]} item={{ pos, name }} />);
  };
  return (
    <div ref={box} className={`edw${payments ? " has-pay" : ""}`} style={{ "--pay": `${roomFor(amounts)}px` } as CSSProperties}>
      {children}
      {pays.map((pay, i) => (
        <button key={i} type="button" className={`ip${pay.paid.length ? " paid" : ""}`} style={{ top: tops[i] ?? 0 }} aria-label={`${pay.name}: ${amounts[i] || t("add_expense")}`}
          onMouseDown={(e) => e.preventDefault()} onClick={() => openItem(pay)}>{amounts[i] || t("budget_item_add")}</button>
      ))}
    </div>
  );
}

export function BudgetBar({ note }: { note: Note }) {
  const kashy = useNoteKashy(note);
  if (!note.budget || !kashy) return null;
  if (kashy.t !== "ready") {
    const missing = kashy.t === "missing";
    return (
      <div className="bbar" onMouseDown={(e) => e.preventDefault()}>
        <div className="t">
          <span className="m"><b>{t("budget_total", formatKyat(note.budget))}</b><small>{t(missing ? "get_kashy_to_track" : "kashy_unreachable")}</small></span>
          <button className="btn pri" type="button" onClick={missing ? getKashy : () => void readKashy(note.id)}>{t(missing ? "get_kashy" : "retry")}</button>
        </div>
      </div>
    );
  }
  const totals = budgetTotals(note.budget, kashy.payments);
  return (
    <div className="bbar" onMouseDown={(e) => e.preventDefault()}>
      <div className="t">
        <button className="m" type="button" title={t("see_payments")} onClick={() => openDialog(<PaymentsDialog note={note} />)}>
          <b className={totals.over ? "red" : undefined}>{leftText(totals.left)}</b>
          <small>{t("budget_spent_of", formatKyat(totals.spent), formatKyat(note.budget))}</small>
        </button>
        <button className="btn pri" type="button" aria-label={t("add_expense")} onClick={addExpense}><Icon name="Plus" size={14} />{t("expense")}</button>
      </div>
      <div className="pg" aria-hidden="true"><i className={totals.over ? "over" : undefined} style={{ width: `${totals.share * 100}%` }} /></div>
    </div>
  );
}

/* ---------- dialogs ---------- */

function getKashy() {
  api.openLink(GET_KASHY).catch(() => toast(t("action_failed")));
}

/** The wallet button in the toolbar. */
export async function openBudget(note: Note) {
  const kashy = await readKashy(note.id);
  const now = openedNote(useStore.getState());
  if (!now || now.locked || now.deletedAt !== null) return;
  if (kashy.t !== "missing") return openDialog(<BudgetDialog note={now} />);
  openDialog(
    <DialogCard title={t("kashy_title")} message={t("kashy_message")} onDismiss={backToNote}
      actions={[{ label: t("not_now"), run: backToNote }, { label: t("get_kashy"), primary: true, run: () => { getKashy(); backToNote(); } }]} />,
  );
}

/** Starts with the item the caret is on. Until the note is first clicked its caret means nothing. */
function addExpense() {
  const { state } = useKashy.getState();
  const item = open?.touched.current && state?.t === "ready" ? itemAtCaret(open.editor.state, state.payments) : null;
  openDialog(<ExpenseDialog item={item} />);
}

function AmountField({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const caret = useRef<number | null>(null);
  // A letter changes nothing but would still move the caret.
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  useLayoutEffect(() => {
    if (caret.current !== null) input.current!.setSelectionRange(caret.current, caret.current);
    caret.current = null;
  });
  return (
    <label className="fl">{t("amount_kyat")}
      <input ref={input} className="amt" type="text" inputMode="numeric" autoComplete="off" placeholder="0" autoFocus value={value} onFocus={(e) => e.target.select()}
        onChange={(e) => {
          const { value: typed, selectionStart } = e.target;
          const shown = groupKyat(typed);
          caret.current = groupedCaret(typed, selectionStart ?? typed.length, shown);
          onChange(shown);
          redraw();
        }} />
    </label>
  );
}

function BudgetDialog({ note }: { note: Note }) {
  const [stay] = useState(() => useStore.getState().session);
  const [typed, setTyped] = useState(note.budget ? formatKyat(note.budget) : "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const kashy = useNoteKashy(note);
  const amount = parseKyat(typed);

  const put = async (budget: number, then: () => void) => {
    if (busy) return;
    setBusy(true);
    setError("");
    if (!(await setBudget(note, budget))) {
      setBusy(false);
      return setError(t("action_failed"));
    }
    then();
    closeDialog();
    backToNote();
  };
  const save = () => { if (amount) void put(amount, () => { if (stay) edit(stay, (state) => writeBudgetLine(state, amount)); }); };
  const remove = () => void put(0, () => {
    const paid = kashy?.t === "ready" ? kashy.payments.length : 0;
    toast(paid ? tn("budget_removed_payments", paid) : t("budget_removed"));
  });
  return (
    <DialogCard title={t("budget")} sticky={busy} onDismiss={backToNote} onSubmit={save} actions={[
      ...(note.budget ? [{ label: t("remove_budget"), danger: true, keepOpen: true, disabled: busy, run: remove }] : []),
      { label: t("cancel"), disabled: busy, run: backToNote },
      { label: t("save"), primary: true, submit: true, disabled: !amount || busy },
    ]}>
      <AmountField value={typed} onChange={setTyped} />
      <p className="sec">{t("budget_hint")}</p>
      <div className="err" role="alert">{error}</div>
    </DialogCard>
  );
}

function WalletPicker({ wallets, wallet, onPick }: { wallets: KashyWallet[]; wallet: KashyWallet; onPick: (uid: string) => void }) {
  const isOpen = useOverlay((o) => o.menu?.from === "wallet");
  const show = (el: HTMLElement) => openMenu({
    from: "wallet", ...under(el, "right"), width: Math.max(el.offsetWidth, 176), className: "pick", inDialog: true,
    content: wallets.map((w) => <MenuItem key={w.uid} checked={w.uid === wallet.uid} label={w.name} onClick={() => { closeMenu(); onPick(w.uid); el.focus(); }} />),
  });
  return (
    <div className="fl w">
      <span id="l-wallet">{t("kashy_wallet")}</span>
      <button className="dd" type="button" id="dd-wallet" data-menu="wallet" aria-haspopup="menu" aria-expanded={isOpen} aria-labelledby="l-wallet dd-wallet" onClick={(e) => show(e.currentTarget)}>
        <span>{wallet.name}</span><Icon name="Chevron" size={13} />
      </button>
    </div>
  );
}

/** Edits `payment`, or adds one, for the checklist item `item` if there is one. */
function ExpenseDialog({ payment, item }: { payment?: Payment; item?: Item | null }) {
  const [stay] = useState(() => useStore.getState().session);
  const kashy = useKashy((k) => k.state);
  const last = useStore((s) => s.settings.kashyWallet);
  const shownAmount = payment ? formatKyat(payment.amount) : "";
  const [typed, setTyped] = useState(shownAmount);
  const [name, setName] = useState(payment?.name ?? item?.name ?? "");
  const [picked, setPicked] = useState(payment?.walletUid ?? last);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const wallets = kashy?.t === "ready" ? kashy.wallets : [];
  const wallet = wallets.find((w) => w.uid === picked) ?? wallets.find((w) => w.selected) ?? wallets[0];
  // An amount left as it was keeps any fraction the field can't show.
  const amount = payment && typed === shownAmount ? payment.amount : parseKyat(typed);

  const failed = (message: string) => { setBusy(false); setError(message); };
  const done = (message: string) => { closeDialog(); toast(message); backToNote(); };

  const save = async () => {
    if (busy || !amount || !wallet || !stay) return;
    setBusy(true);
    setError("");
    const clean = payment && name === payment.name ? name : cleanPaymentName(name) || t("expense");
    const id = isSameStay(stay) ? await savedId() : null;
    if (id === null) return failed(t("kashy_save_failed"));
    if (payment) {
      const now = await readKashy(id);
      if (now.t !== "ready") return failed(t("kashy_unreachable"));
      if (!now.payments.some((p) => p.uid === payment.uid)) return failed(t("kashy_payment_gone"));
    }
    try {
      await api.kashySave(id, { uid: payment?.uid ?? null, name: clean, amount, walletUid: wallet.uid, timestamp: payment?.timestamp ?? null });
    } catch (e) {
      console.error(e);
      return failed(t("kashy_save_failed"));
    }
    const now = await readKashy(id);
    if (payment) {
      const others = now.t === "ready" ? now.payments.filter((p) => p.uid !== payment.uid) : [];
      edit(stay, (state) => renamePaidItem(state, payment.name, clean, others));
    } else {
      void setSetting("kashyWallet", wallet.uid);
      edit(stay, (state) => tickPaidItem(state, clean, item ?? null));
    }
    done(t(payment ? "kashy_updated" : "kashy_saved"));
  };

  const remove = async (uid: string) => {
    setBusy(true);
    setError("");
    try {
      await api.kashyDelete(uid);
    } catch (e) {
      console.error(e);
      return failed(t("kashy_delete_failed"));
    }
    if (stay) await readKashy(stay.noteId);
    done(t("kashy_deleted"));
  };

  return (
    <DialogCard title={t(payment ? "edit_expense" : "add_expense")} sticky={busy} onDismiss={backToNote} onSubmit={() => void save()} actions={[
      ...(payment ? [{ label: t("delete"), danger: true, keepOpen: true, disabled: busy, run: () => void remove(payment.uid) }] : []),
      { label: t("cancel"), disabled: busy, run: backToNote },
      { label: t("save"), primary: true, submit: true, disabled: busy || !amount || !wallet },
    ]}>
      <AmountField value={typed} onChange={setTyped} />
      <label className="fl">{t("expense_for")}<input type="text" autoComplete="off" placeholder={t("expense_for_hint")} value={name} onChange={(e) => setName(e.target.value)} /></label>
      {wallet && <WalletPicker wallets={wallets} wallet={wallet} onPick={setPicked} />}
      {kashy?.t !== "ready" ? <Unreachable noteId={stay?.noteId ?? DRAFT_ID} /> : !wallet && <div className="err" role="alert">{t("kashy_no_wallet")}</div>}
      <div className="err" role="alert">{error}</div>
      <DialogMenu />
    </DialogCard>
  );
}

const Unreachable = ({ noteId }: { noteId: number }) => (
  <div className="fl w"><span className="err" role="alert">{t("kashy_unreachable")}</span><button className="btn" type="button" onClick={() => void readKashy(noteId)}>{t("retry")}</button></div>
);

function PaymentsDialog({ note }: { note: Note }) {
  const kashy = useNoteKashy(note);
  const payments = kashy?.t === "ready" ? kashy.payments : null;
  const totals = budgetTotals(note.budget, payments ?? []);
  return (
    <DialogCard title={t("payments")} onDismiss={backToNote} actions={[
      { label: t("close"), run: backToNote },
      { label: t("budget_expense"), primary: true, disabled: !payments, keepOpen: true, run: addExpense },
    ]}>
      {!payments ? <Unreachable noteId={note.id} /> : (
        <div className="pays">
          {payments.map((p) => (
            <button key={p.uid} className="pr" type="button" onClick={() => openDialog(<ExpenseDialog payment={p} />)}>
              <span>{nameOf(p)}</span><b>−{formatKyat(p.amount)}</b><Icon name="Chevron" size={15} />
            </button>
          ))}
          {!payments.length && <p className="sec">{t("no_payments")}</p>}
          <div className="tot"><span>{t("budget_spent")}</span><span>{formatKyat(totals.spent)}</span></div>
          <div className={`lft${totals.over ? " red" : ""}`}>{leftText(totals.left)}</div>
        </div>
      )}
    </DialogCard>
  );
}
