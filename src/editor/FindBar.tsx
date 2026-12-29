import { TextSelection } from "@tiptap/pm/state";
import { useEditorState, type Editor } from "@tiptap/react";
import { useEffect, useRef, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { t } from "../i18n";
import { useStore } from "../store";
import { Icon } from "../ui/Icon";
import { useOverlay } from "../ui/overlay";
import { findKey, stepFind } from "./find";

/** After the next draw, when the match has its mark. */
const showCurrent = (editor: Editor) =>
  requestAnimationFrame(() => { if (!editor.isDestroyed) editor.view.dom.querySelector(".fd.cur")?.scrollIntoView({ block: "nearest" }); });

export function FindBar({ editor, query, focus }: { editor: Editor; query: string; focus: number }) {
  const input = useRef<HTMLInputElement>(null);
  const { at, count } = useEditorState({
    editor,
    selector: ({ editor: e }) => { const now = findKey.getState(e.state); return { at: now?.index ?? 0, count: now?.hits.length ?? 0 }; },
  });

  useEffect(() => { input.current!.focus(); input.current!.select(); }, [focus]);

  const step = (by: 1 | -1) => {
    editor.view.dispatch(stepFind(editor.state, by));
    showCurrent(editor);
  };
  const close = () => {
    const now = findKey.getState(editor.state);
    const hit = now?.hits[now.index];
    if (editor.isEditable && hit && !hit.cell && input.current === document.activeElement) {
      editor.view.dispatch(editor.state.tr.setSelection(TextSelection.create(editor.state.doc, hit.from, hit.to)));
      editor.view.focus();
    }
    useStore.setState({ find: null });
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const { menu, dialog, pin } = useOverlay.getState();
      if (e.isComposing || menu || dialog || pin || useStore.getState().searching) return;
      if (e.key === "F3") step(e.shiftKey ? -1 : 1);
      else if (e.key === "Escape" && !editor.view.dom.querySelector(".drw.act")) close();
    };
    // Before anything else gets the key: the editor marks every Escape as handled, and what else it closes must still
    // be open to tell that this one isn't for the search.
    addEventListener("keydown", onKeyDown, true);
    return () => removeEventListener("keydown", onKeyDown, true);
  });

  const onEnter = (e: ReactKeyboardEvent) => {
    if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
    e.preventDefault();
    step(e.shiftKey ? -1 : 1);
  };

  return (
    <div className="fb" role="search" aria-label={t("find_in_note")}>
      <div className="find">
        <Icon name="Search" size={16} />
        <input ref={input} type="text" aria-label={t("find_in_note")} placeholder={t("find_in_note")} autoComplete="off" spellCheck={false} value={query} onKeyDown={onEnter}
          onChange={(e) => { const { value } = e.target; useStore.setState((s) => ({ find: s.find && { ...s.find, query: value } })); showCurrent(editor); }} />
        <span className="fc" role="status">{query.trim() && (count ? t("find_count", at + 1, count) : t("find_none"))}</span>
        <button className="ib up" type="button" aria-label={t("find_previous")} title={`${t("find_previous")} (Shift+F3)`} disabled={!count} onClick={() => step(-1)}><Icon name="Chevron" size={16} /></button>
        <button className="ib down" type="button" aria-label={t("find_next")} title={`${t("find_next")} (F3)`} disabled={!count} onClick={() => step(1)}><Icon name="Chevron" size={16} /></button>
        <button className="ib" type="button" aria-label={t("close_search")} title={`${t("close_search")} (Esc)`} onClick={close}><Icon name="Close" size={14} /></button>
      </div>
    </div>
  );
}
