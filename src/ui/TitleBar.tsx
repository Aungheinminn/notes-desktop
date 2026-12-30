import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { t } from "../i18n";
import { useStore } from "../store";
import { Icon } from "./Icon";
import { useOverlay } from "./overlay";
import { askUpdate } from "./Update";

const appWindow = getCurrentWindow();

export function TitleBar() {
  const [maximized, setMaximized] = useState(false);
  const update = useStore((s) => s.update);
  const pin = useOverlay((o) => o.pin);
  useEffect(() => {
    const onResize = () => void appWindow.isMaximized().then(setMaximized);
    onResize();
    addEventListener("resize", onResize);
    return () => removeEventListener("resize", onResize);
  }, []);

  return (
    <div className="tb" data-tauri-drag-region>
      <button className="ib ham" type="button" aria-label={t("open_menu")} onClick={() => useStore.setState((s) => ({ sidebarOpen: !s.sidebarOpen }))}><Icon name="ListBulleted" size={16} /></button>
      <svg className="logo" viewBox="20 20 68 68" aria-hidden="true" data-tauri-drag-region>
        <rect x="20" y="20" width="68" height="68" fill="#F7F3E8" />
        <g transform="translate(14 15) scale(.158)">
          <path d="M120 410q40-40 80 0t80 0t80 0" fill="none" stroke="#0F766E" strokeWidth="22" strokeLinecap="round" />
          <g transform="rotate(35 256 240)">
            <path d="M256 20C350 110 346 270 256 370C166 270 162 110 256 20z" fill="#14B8A6" />
            <path d="M256 80V440" stroke="#0F766E" strokeWidth="16" strokeLinecap="round" />
          </g>
        </g>
      </svg>
      <span data-tauri-drag-region>Notenest</span>
      <span className="drag" data-tauri-drag-region />
      {/* Only in narrow windows, where the sidebar and its own row are hidden. */}
      {update && !pin && <button className="upd" type="button" onClick={() => askUpdate(update)}>{t("update_to", update)}</button>}
      <button className="cb" type="button" tabIndex={-1} aria-label={t("minimize")} onClick={() => void appWindow.minimize()}><svg viewBox="0 0 10 10" stroke="currentColor"><path d="M0 5h10" /></svg></button>
      <button className="cb" type="button" tabIndex={-1} aria-label={t(maximized ? "restore_window" : "maximize")} onClick={() => void appWindow.toggleMaximize()}>
        <svg viewBox="0 0 10 10" fill="none" stroke="currentColor">
          {maximized ? <path d="M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7z" /> : <rect x=".5" y=".5" width="9" height="9" rx="1" />}
        </svg>
      </button>
      <button className="cb x" type="button" tabIndex={-1} aria-label={t("close")} onClick={() => void appWindow.close()}><svg viewBox="0 0 10 10" stroke="currentColor"><path d="M0 0l10 10M10 0L0 10" /></svg></button>
    </div>
  );
}
