import { useEditorState, type Editor } from "@tiptap/react";
import { useRef, useState, type CSSProperties, type PointerEvent, type ReactNode } from "react";
import { t } from "../i18n";
import { customColor, isCustom, LINE_STYLES, type LineStyle } from "../lib/richdoc";
import { Icon, type IconName } from "../ui/Icon";
import { changeIndent, formatState, setStyle, setTextColor, toggleList, toggleMark, toggleQuote, type Command } from "./commands";
import { STYLE_MARKS, type StyleMark } from "./convert";

const STYLE_NAMES = { title: "style_title", heading: "style_heading", subheading: "style_subheading", body: "style_body", mono: "style_monospaced" } as const;
const STYLE_LOOKS: Record<LineStyle, CSSProperties> = {
  title: { fontSize: 20, fontWeight: 700 }, heading: { fontSize: 17, fontWeight: 700 }, subheading: { fontSize: 15, fontWeight: 600 }, body: {}, mono: { fontFamily: "var(--f-mono)", fontSize: 13 },
};
const MARKS: [StyleMark, "bold" | "italic" | "underline" | "strikethrough", ReactNode, string][] = [
  ["bold", "bold", <b>B</b>, "Ctrl+B"], ["italic", "italic", <i>I</i>, "Ctrl+I"], ["underline", "underline", <u>U</u>, "Ctrl+U"], ["strike", "strikethrough", <s>S</s>, "Ctrl+Shift+X"],
];
const COLORS = ["blue", "mint", "orange", "pink"] as const;

export function FormatPanel({ editor }: { editor: Editor }) {
  const [custom, setCustom] = useState(false);
  const now = useEditorState({ editor, selector: ({ editor: e }) => formatState(e.state) });
  const run = (command: Command) => { command(editor.state, editor.view.dispatch); editor.view.focus(); };

  if (custom) return <CustomColor onBack={() => setCustom(false)} onPick={(rgb) => { run(setTextColor(customColor(rgb))); setCustom(false); }} />;

  const button = (icon: IconName, label: string, command: Command, pressed?: boolean) => (
    <button type="button" aria-label={label} title={label} aria-pressed={pressed} onClick={() => run(command)}><Icon name={icon} size={17} /></button>
  );
  return (
    <div className="fpi">
      <div className="fps">
        {LINE_STYLES.map((s) => <button key={s} type="button" style={STYLE_LOOKS[s]} aria-pressed={now.style === s} onClick={() => run(setStyle(s))}>{t(STYLE_NAMES[s])}</button>)}
      </div>
      <div className="fpg">
        {MARKS.map(([mark, name, letter, keys]) => (
          <button key={mark} type="button" aria-label={t(name)} title={`${t(name)} (${keys})`} aria-pressed={(now.marks & STYLE_MARKS[mark]) !== 0} onClick={() => run(toggleMark(mark))}><span>{letter}</span></button>
        ))}
      </div>
      <div className="fpr">
        <div className="fpg">
          {button("ListBulleted", t("list_bulleted"), toggleList("bullet"), now.list === "bullet")}
          {button("ListDashed", t("list_dashed"), toggleList("dash"), now.list === "dash")}
          {button("ListNumbered", t("list_numbered"), toggleList("number"), now.list === "number")}
        </div>
        <div className="fpg">
          {button("Outdent", t("outdent"), changeIndent(-1))}
          {button("Indent", t("indent"), changeIndent(1))}
          {button("Quote", t("block_quote"), toggleQuote, now.quote)}
        </div>
      </div>
      <div className="tcs" role="group" aria-label={t("text_color")}>
        <button type="button" aria-label={t("text_color_default")} title={t("text_color_default")} aria-pressed={now.color === 0} onClick={() => run(setTextColor(0))}>A</button>
        {COLORS.map((c, i) => (
          <button key={c} type="button" style={{ "--sw": `var(--tc${i + 1})`, background: "var(--sw)" } as CSSProperties} aria-label={t(`text_color_${c}`)} title={t(`text_color_${c}`)}
            aria-pressed={now.color === i + 1} onClick={() => run(setTextColor(i + 1))} />
        ))}
        <button className="cus" type="button" aria-label={t("text_color_custom")} title={t("text_color_custom")} aria-pressed={now.color !== null && isCustom(now.color)} onClick={() => setCustom(true)} />
      </div>
    </div>
  );
}

function hsvToRgb(h: number, s: number, v: number): number {
  const channel = (n: number) => {
    const k = (n + h / 60) % 6;
    return Math.round(255 * (v - v * s * Math.max(0, Math.min(k, 4 - k, 1))));
  };
  return (channel(5) << 16) | (channel(3) << 8) | channel(1);
}

function CustomColor({ onBack, onPick }: { onBack: () => void; onPick: (rgb: number) => void }) {
  const [hue, setHue] = useState(282);
  const [[s, v], setSV] = useState([0.62, 0.74]);
  const square = useRef<HTMLDivElement>(null);
  const rgb = hsvToRgb(hue, s, v);
  const css = `#${rgb.toString(16).padStart(6, "0")}`;
  const drag = (e: PointerEvent) => {
    if (!e.buttons) return;
    const box = square.current!.getBoundingClientRect();
    const part = (x: number) => Math.min(Math.max(x, 0), 1);
    setSV([part((e.clientX - box.left) / box.width), 1 - part((e.clientY - box.top) / box.height)]);
  };
  return (
    <div className="cp">
      <div className="r" style={{ fontWeight: 600 }}><button className="ib" type="button" aria-label={t("back")} onClick={onBack}><Icon name="Back" size={16} /></button>{t("text_color_custom")}</div>
      <div className="sq" ref={square} style={{ "--h": hue } as CSSProperties} onPointerDown={(e) => { square.current!.setPointerCapture(e.pointerId); drag(e); }} onPointerMove={drag}>
        <i style={{ left: `${s * 100}%`, top: `${(1 - v) * 100}%`, background: css }} />
      </div>
      <input type="range" min={0} max={359} value={hue} aria-label={t("hue")} onChange={(e) => setHue(Number(e.target.value))} />
      <div className="r"><b style={{ color: css }}>Aa</b><button className="btn pri" type="button" onClick={() => onPick(rgb)}>{t("done")}</button></div>
    </div>
  );
}
