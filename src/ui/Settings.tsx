import type { ReactNode } from "react";
import type { Settings } from "../api";
import { t } from "../i18n";
import { setSetting, useStore } from "../store";
import { Icon } from "./Icon";
import { AccountSettings } from "./AccountSettings";
import { DriveSettings } from "./DriveSettings";
import { changePin, removePin } from "./locked";
import { AboutSettings } from "./Update";
import { closeMenu, MenuItem, openMenu, under, useOverlay } from "./overlay";

type Choice<T> = [value: T, label: string, size?: number];

export function Dropdown<K extends "theme" | "language" | "sort" | "textSize" | "autoBackup">({ setting, label, hint, choices }: { setting: K; label: string; hint?: string; choices: Choice<Settings[K]>[] }) {
  const value = useStore((s) => s.settings[setting]);
  const isOpen = useOverlay((o) => o.menu?.from === `set-${setting}`);
  const open = (el: HTMLElement) => openMenu({
    from: `set-${setting}`, ...under(el, "right"), width: Math.max(el.offsetWidth, 176), className: "pick",
    content: choices.map(([v, text, size]) => (
      <MenuItem key={v} checked={v === value} label={<span style={{ fontSize: size }}>{text}</span>}
        onClick={() => { closeMenu(); void setSetting(setting, v); el.focus(); }} />
    )),
  });
  return (
    <div className="sr">
      <span className="l"><span id={`l-${setting}`}>{label}</span>{hint && <small>{hint}</small>}</span>
      <button className="dd" type="button" id={`dd-${setting}`} data-menu={`set-${setting}`} aria-haspopup="menu" aria-expanded={isOpen} aria-labelledby={`l-${setting} dd-${setting}`}
        onClick={(e) => open(e.currentTarget)}>
        <span>{choices.find(([v]) => v === value)?.[1]}</span><Icon name="Chevron" size={13} />
      </button>
    </div>
  );
}

function Switch({ setting, label, hint, disabled = false }: { setting: "groupByDate" | "ruledLines" | "noteColors"; label: string; hint?: string; disabled?: boolean }) {
  const on = useStore((s) => s.settings[setting]);
  return (
    <button className="sr" type="button" role="switch" aria-checked={on && !disabled} disabled={disabled} onClick={() => void setSetting(setting, !on)}>
      <span className="l">{label}{hint && <small>{hint}</small>}</span><i className="sw" />
    </button>
  );
}

const Group = ({ title, children }: { title: string; children: ReactNode }) => <><h3>{title}</h3><div className="sg">{children}</div></>;

export function SettingsPage() {
  const byTitle = useStore((s) => s.settings.sort === "TITLE");
  const hasPin = useStore((s) => s.vault.hasPin);
  return (
    <section className="set">
      <div className="set-i">
        <h2>{t("settings")}</h2>
        <AccountSettings />
        <DriveSettings />
        <Group title={t("appearance")}>
          <Dropdown setting="theme" label={t("theme")} choices={[["SYSTEM", t("theme_system")], ["LIGHT", t("theme_light")], ["DARK", t("theme_dark")]]} />
          <Dropdown setting="language" label={t("language")} choices={[["SYSTEM", t("language_system")], ["ENGLISH", t("language_english")], ["BURMESE", t("language_burmese")]]} />
        </Group>
        <Group title={t("notes")}>
          <Dropdown setting="sort" label={t("sort_by")} choices={[["EDITED", t("sort_edited")], ["CREATED", t("sort_created")], ["TITLE", t("sort_title")]]} />
          <Switch setting="groupByDate" label={t("group_by_date")} hint={byTitle ? t("group_by_date_title_hint") : undefined} disabled={byTitle} />
        </Group>
        <Group title={t("editor_section")}>
          <Dropdown setting="textSize" label={t("text_size")} choices={[["SMALL", t("text_size_small"), 13], ["MEDIUM", t("text_size_medium"), 16], ["LARGE", t("text_size_large"), 19]]} />
          <Switch setting="ruledLines" label={t("line_dividers")} hint={t("line_dividers_hint")} />
          <Switch setting="noteColors" label={t("note_colors_setting")} hint={t("note_colors_setting_hint")} />
        </Group>
        <Group title={t("locked_notes")}>
          <button className="sr" type="button" onClick={() => void changePin()}><span className="l">{t(hasPin ? "change_pin" : "set_up_pin")}</span><Icon name="Chevron" size={15} /></button>
          {hasPin && <button className="sr" type="button" onClick={removePin}><span className="l red">{t("remove_pin")}</span></button>}
        </Group>
        <AboutSettings />
      </div>
    </section>
  );
}
