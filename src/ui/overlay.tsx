import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type KeyboardEvent } from "react";
import { create } from "zustand";
import { Icon, type IconName } from "./Icon";

interface MenuSpec {
  /** Names what opened it, so a second click on that control closes it instead of opening it again. */
  from: string;
  x: number;
  y: number;
  align?: "left" | "center" | "right";
  /** Where the menu's bottom goes when there is no room for it below. */
  above?: number;
  width?: number;
  className?: string;
  /** Opened from a dialog, which draws it with `DialogMenu`: nothing outside a modal dialog shows above it. */
  inDialog?: boolean;
  content: ReactNode;
}
/** What the PIN screen is asked to do; `Pin.tsx` draws it. */
export interface PinSpec {
  mode: "unlock" | "create" | "change" | "reset" | "remove";
  title: string;
  /** Good news shown until something is typed, such as a PIN that was just changed. */
  notice?: string;
  /** The PIN was right, or the new one is saved. The vault is open. */
  done: () => void;
  /** Keeps a new PIN some other way than on its own. */
  save?: (pin: string) => Promise<void>;
  forgot?: () => void;
  closed?: () => void;
}

interface Toast { id: number; message: string; action?: string; run?: () => void }

export const useOverlay = create<{ menu: MenuSpec | null; dialog: ReactNode; secret: boolean; pin: PinSpec | null; toast: Toast | null }>(() => ({ menu: null, dialog: null, secret: false, pin: null, toast: null }));
const set = useOverlay.setState;

export const closeMenu = () => set({ menu: null });
export function openMenu(menu: MenuSpec) {
  set({ menu: useOverlay.getState().menu?.from === menu.from && menu.from ? null : menu });
}
/** `secret` keeps it out of screenshots and screen sharing. */
export const openDialog = (dialog: ReactNode, secret = false) => set({ dialog, secret, menu: null });
/** The message goes too: its Undo could put back a locked note's text from before it was edited. */
export const askPin = (pin: PinSpec) => set({ pin, menu: null, dialog: null, toast: null });
export const closePin = () => set({ pin: null });
export const closeDialog = () => set({ dialog: null, secret: false, menu: null });

let toastId = 0;
export const toast = (message: string, action?: string, run?: () => void) => set({ toast: { id: ++toastId, message, action, run } });

/** Below a control, lined up with one of its edges or its middle. */
export function under(el: Element, align: MenuSpec["align"] = "left"): Pick<MenuSpec, "x" | "y" | "align" | "above"> {
  const r = el.getBoundingClientRect();
  return { x: align === "left" ? r.left : align === "right" ? r.right : (r.left + r.right) / 2, y: r.bottom + 4, above: r.top - 4, align };
}

const MARGIN = 8;

function MenuHost({ menu }: { menu: MenuSpec }) {
  const ref = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState({ left: menu.x, top: menu.y });

  useLayoutEffect(() => {
    const { offsetWidth: w, offsetHeight: h } = ref.current!;
    const left = menu.x - (menu.align === "right" ? w : menu.align === "center" ? w / 2 : 0);
    const top = menu.above !== undefined && menu.y + h > innerHeight - MARGIN ? menu.above - h : menu.y;
    setAt({ left: Math.max(MARGIN, Math.min(left, innerWidth - w - MARGIN)), top: Math.max(MARGIN, Math.min(top, innerHeight - h - MARGIN)) });
  }, [menu]);

  useEffect(() => {
    const outside = (e: PointerEvent) => {
      const target = e.target as Element;
      // The control that opened it handles its own second click.
      if (!ref.current?.contains(target) && !target.closest(`[data-menu="${menu.from}"]`)) closeMenu();
    };
    document.addEventListener("pointerdown", outside, true);
    addEventListener("blur", closeMenu);
    return () => { document.removeEventListener("pointerdown", outside, true); removeEventListener("blur", closeMenu); };
  }, [menu]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const items = [...ref.current!.querySelectorAll<HTMLElement>(".mi:not(:disabled)")];
    if (!items.length) return;
    e.preventDefault();
    const now = items.indexOf(document.activeElement as HTMLElement);
    items[(now + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
  };

  return (
    <div ref={ref} className={`menu ${menu.className ?? ""}`} role="menu" style={{ ...at, width: menu.width }} onKeyDown={onKeyDown}
      // Keeps the caret in the note while its format is being picked.
      onMouseDown={(e) => { if (!(e.target as Element).closest("input")) e.preventDefault(); }}>
      {menu.content}
    </div>
  );
}

export function MenuItem({ icon, label, onClick, red, checked, disabled, children }: { icon?: IconName; label?: ReactNode; onClick: () => void; red?: boolean; checked?: boolean; disabled?: boolean; children?: ReactNode }) {
  return (
    <button className={`mi${red ? " red" : ""}`} type="button" role={checked === undefined ? "menuitem" : "menuitemradio"} aria-checked={checked} disabled={disabled}
      autoFocus={checked} onClick={onClick}>
      {icon && <Icon name={icon} size={17} />}
      <span>{label}{children}</span>
      {checked && <span className="tick"><Icon name="Check" size={16} /></span>}
    </button>
  );
}

export function DialogMenu() {
  const menu = useOverlay((o) => o.menu);
  return menu?.inDialog ? <MenuHost key={menu.from} menu={menu} /> : null;
}

const TOAST_MS = 6000;

function ToastHost({ spec }: { spec: Toast }) {
  useEffect(() => {
    const timer = setTimeout(() => set({ toast: null }), TOAST_MS);
    return () => clearTimeout(timer);
  }, [spec]);
  return (
    <div className="toast" role="status">
      <span>{spec.message}</span>
      {spec.action && <button type="button" onClick={() => { set({ toast: null }); spec.run?.(); }}>{spec.action}</button>}
    </div>
  );
}

export function Overlay() {
  const { menu, dialog, toast: message } = useOverlay();
  return (
    <>
      {menu && !menu.inDialog && <MenuHost key={menu.from} menu={menu} />}
      {dialog}
      {message && <ToastHost key={message.id} spec={message} />}
    </>
  );
}
