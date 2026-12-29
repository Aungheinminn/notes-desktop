import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { api } from "./api";
import { NoteEditor } from "./editor/NoteEditor";
import { t } from "./i18n";
import { beforeClose, canFind, canSync, newNote, newNoteFromTaskbar, onBlur, onFocus, openFind, openSearch, relock, sync, useStore } from "./store";
import { newFolder } from "./ui/actions";
import { NoteList } from "./ui/NoteList";
import { openLocked } from "./ui/locked";
import { closeMenu, closePin, Overlay, useOverlay } from "./ui/overlay";
import { Pin } from "./ui/Pin";
import { Search } from "./ui/Search";
import { SettingsPage } from "./ui/Settings";
import { Sidebar } from "./ui/Sidebar";
import { TitleBar } from "./ui/TitleBar";

const widthClass = () => (innerWidth < 640 ? "w-sm" : innerWidth < 940 ? "w-md" : "");

/** Keys the browser engine would otherwise answer itself: reload, find, print, save, downloads. */
const BROWSER_KEYS = new Set(["r", "f", "g", "p", "s", "j", "o"]);

function onKeyDown(e: KeyboardEvent) {
  const mod = e.ctrlKey || e.metaKey;
  const key = e.key.toLowerCase();
  if (["F3", "F5", "F7"].includes(e.key) || (mod && BROWSER_KEYS.has(key))) e.preventDefault();
  if (e.key === "F5") void sync();
  if (e.key === "Escape") {
    if (useOverlay.getState().menu) { e.preventDefault(); closeMenu(); }
    return;
  }
  const { dialog, pin } = useOverlay.getState();
  const state = useStore.getState();
  const findable = !dialog && !pin && !state.searching && canFind(state);
  if (e.key === "F3" && findable && !state.find) openFind();
  if (!mod || e.altKey || dialog || pin) return;
  if (key === "n") {
    e.preventDefault();
    closeMenu();
    if (e.shiftKey) newFolder(); else newNote();
  } else if (e.shiftKey && key === "l") {
    e.preventDefault();
    closeMenu();
    useStore.setState({ searching: false });
    void openLocked();
  } else if (!e.shiftKey && (key === "k" || key === "f")) {
    e.preventDefault();
    closeMenu();
    if (key === "f" && findable) openFind(); else openSearch();
  }
}

/** How long the closed app may stay behind, unseen, to send the last changes. The next start sends what is left. */
const LAST_SYNC_MS = 8_000;

/** Locked notes left on screen are hidden again after this long without a key or the mouse. */
const IDLE_MS = 5 * 60_000;

function cancelPin() {
  const { pin } = useOverlay.getState();
  if (pin) { closePin(); pin.closed?.(); }
}

function hideLocked() {
  cancelPin();
  void relock();
}

/** Closes what is in the way as Escape would. A dialog that can't be left, such as a new recovery key, stays in front. */
function onNewNoteTask() {
  closeMenu();
  cancelPin();
  document.querySelector("dialog[open]")?.dispatchEvent(new Event("cancel", { cancelable: true }));
  void newNoteFromTaskbar();
}

/** The engine's own menu is only useful where there is text to cut, copy or paste. */
function onContextMenu(e: MouseEvent) {
  if (!(e.target as Element).closest("input, textarea, [contenteditable=true]")) e.preventDefault();
}

export function App() {
  const { ready, error, settings, lang, dark, view, pane, sidebarOpen, searching } = useStore();
  const [width, setWidth] = useState(widthClass);
  const pin = useOverlay((o) => o.pin);
  const secretDialog = useOverlay((o) => o.secret);
  const secret = view.t === "locked" || pin !== null;

  useEffect(() => {
    const onResize = () => setWidth(widthClass());
    addEventListener("resize", onResize);
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("contextmenu", onContextMenu);
    const appWindow = getCurrentWindow();
    const closing = appWindow.onCloseRequested(async (e) => {
      if (!(await beforeClose())) return e.preventDefault();
      const state = useStore.getState();
      if (!canSync(state) || !state.account.sync.hasChanges) return;
      await appWindow.hide();
      await Promise.race([sync({ retries: false, visible: false }), new Promise((resolve) => setTimeout(resolve, LAST_SYNC_MS))]);
      // Opened again meanwhile.
      if (await appWindow.isVisible()) e.preventDefault();
    });
    const asked = listen("new-note", onNewNoteTask);
    addEventListener("focus", onFocus);
    addEventListener("blur", onBlur);
    return () => {
      removeEventListener("resize", onResize);
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("contextmenu", onContextMenu);
      removeEventListener("focus", onFocus);
      removeEventListener("blur", onBlur);
      void closing.then((stop) => stop());
      void asked.then((stop) => stop());
    };
  }, []);

  useEffect(() => { if (ready) api.setNewNoteTask(t("new_note")).catch(console.warn); }, [ready, lang]);

  // Keeps locked notes and PIN entry out of screenshots and screen sharing.
  useEffect(() => { void getCurrentWindow().setContentProtected(secret || secretDialog); }, [secret, secretDialog]);
  useEffect(() => {
    if (!secret) return;
    let timer = 0;
    const restart = () => { clearTimeout(timer); timer = window.setTimeout(hideLocked, IDLE_MS); };
    const events = ["keydown", "pointerdown", "pointermove", "wheel"] as const;
    restart();
    events.forEach((e) => document.addEventListener(e, restart, { passive: true }));
    const appWindow = getCurrentWindow();
    const minimizing = appWindow.onResized(async () => { if (await appWindow.isMinimized()) hideLocked(); });
    return () => {
      clearTimeout(timer);
      events.forEach((e) => document.removeEventListener(e, restart));
      void minimizing.then((stop) => stop());
    };
  }, [secret]);

  const classes = ["app", width, pane === "note" && "p-note", sidebarOpen && "nav", settings.ruledLines && "ruled"];
  return (
    <div className={classes.filter(Boolean).join(" ")} lang={lang} data-t={dark ? "dark" : "light"} data-ts={settings.textSize.toLowerCase()}>
      <TitleBar />
      {error ? <div className="fatal"><b>{t("load_failed")}</b><span className="sec">{error}</span></div> : ready && (
        <div className="cols" inert={pin !== null}>
          <Sidebar />
          <div className="veil" onClick={() => useStore.setState({ sidebarOpen: false })} />
          {view.t === "settings" ? <SettingsPage /> : <><NoteList /><NoteEditor /></>}
        </div>
      )}
      {searching && <Search />}
      {pin && <Pin key={`${pin.mode}${pin.notice ?? ""}`} spec={pin} />}
      <Overlay />
    </div>
  );
}
