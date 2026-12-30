import { EditorContent, useEditor, useEditorState, type Editor } from "@tiptap/react";
import { redo, redoDepth, undo, undoDepth } from "@tiptap/pm/history";
import { useEffect, useLayoutEffect, useMemo, useRef, type CSSProperties } from "react";
import { api, type Note } from "../api";
import { t } from "../i18n";
import { editorDate, noteTitle } from "../lib/notes";
import { DEFAULT_ASPECT, docJsonOrNull, loadLines, plainText } from "../lib/richdoc";
import { backToList, contentChanged, deleteForever, openedNote, openFind, restoreNote, useStore, type Session } from "../store";
import { readKashy } from "../kashy";
import { labelsDialog, noteMenu, shareDialog } from "../ui/actions";
import { BudgetBar, BudgetedText, openBudget, useBudgetEditor } from "../ui/budget";
import { Icon, type IconName } from "../ui/Icon";
import { openMenu, toast, under, useOverlay } from "../ui/overlay";
import { markFresh } from "./blocks";
import { formatState, insertBlock, toggleChecklist, toLastLine, type Command } from "./commands";
import { linesFromDoc, linesToContent } from "./convert";
import { findKey, setFindQuery } from "./find";
import { FindBar } from "./FindBar";
import { FormatPanel } from "./FormatPanel";
import { extensions } from "./schema";

const content = (editor: Editor) => {
  const lines = linesFromDoc(editor.state.doc);
  return { body: plainText(lines, t("drawing")), doc: docJsonOrNull(lines) };
};

export function NoteEditor() {
  const session = useStore((s) => s.session);
  const note = useStore(openedNote);
  if (!session || !note) {
    return <section className="note"><div className="nosel"><Icon name="Compose" size={28} /><span>{t("pick_note")}</span></div></section>;
  }
  // Restoring or deleting swaps between reading and editing, which needs a fresh editor.
  return <OpenNote key={`${session.key}${note.deletedAt === null ? "" : "-deleted"}`} session={session} note={note} />;
}

const Back = () => <button className="ib back" type="button" aria-label={t("back")} onClick={() => void backToList()}><Icon name="Back" /></button>;

function OpenNote({ session, note }: { session: Session; note: Note }) {
  const labels = useStore((s) => s.labels);
  const readOnly = note.deletedAt !== null;
  /** Until the note is first clicked its caret means nothing, so tools add at the end instead. */
  const touched = useRef(session.isNew);
  const initial = useMemo(() => linesToContent(loadLines(session.body, session.doc)), [session.key]);

  const editor = useEditor({
    extensions: useMemo(() => extensions((url) => { api.openLink(url).catch(() => toast(t("action_failed"))); }), []),
    content: initial,
    editable: !readOnly,
    enableInputRules: false,
    enablePasteRules: false,
    editorProps: { attributes: { class: "ed", role: "textbox", "aria-multiline": "true", "aria-label": t("notes"), spellcheck: "false" } },
    onFocus: () => { touched.current = true; },
    onUpdate: ({ editor: e, transaction }) => { if (transaction.docChanged) contentChanged(session.key, () => content(e as Editor)); },
  });

  // Not the editor's own autofocus, which waits a frame and would miss a key typed right away.
  useLayoutEffect(() => { if (session.isNew) editor.view.focus(); }, [editor]);

  useBudgetEditor(editor, touched);
  const canBudget = !readOnly && !note.locked;
  useEffect(() => { if (canBudget) void readKashy(note.id); }, [canBudget, note.id]);

  const find = useStore((s) => s.find);
  const query = find?.query ?? "";
  useEffect(() => {
    if (findKey.getState(editor.state)?.query !== query) editor.view.dispatch(setFindQuery(editor.state, query));
  }, [editor, query]);

  const names = labels.filter((l) => note.labels.includes(l.id));
  const toEnd = () => {
    if (readOnly) return;
    const last = editor.state.doc.lastChild;
    if (last?.type.name !== "line") toLastLine(editor.state, editor.view.dispatch);
    editor.commands.focus("end");
  };

  return (
    <section className="note">
      {readOnly ? (
        <div className="eh">
          <div><Back /></div><span />
          <div className="r">
            {!note.locked && <Tool icon="Search" label={t("find_in_note")} keys="Ctrl+F" onClick={openFind} />}
            <button className="btn" type="button" onClick={() => void restoreNote(note.id)}><Icon name="Restore" size={15} />{t("restore")}</button>
            <button className="btn dan" type="button" onClick={() => void deleteForever(note.id)}>{t("delete_forever")}</button>
          </div>
        </div>
      ) : <Toolbar editor={editor} note={note} touched={touched} />}
      {find && <FindBar editor={editor} query={query} focus={find.focus} />}
      {note.locked && readOnly ? <div className="nosel"><Icon name="Lock" size={28} /><span>{t("locked_preview")}</span></div> : <div className="es">
        <div className="ei">
          <p className="nd">{editorDate(note.updatedAt)}</p>
          {names.length > 0 && <div className="lch">{names.map((l) => <button key={l.id} type="button" disabled={readOnly} onClick={() => labelsDialog(note)}><Icon name="Tag" size={12} />{l.name}</button>)}</div>}
          <BudgetedText editor={editor} note={note}><EditorContent editor={editor} /></BudgetedText>
          <div className="rest" onMouseDown={(e) => { e.preventDefault(); toEnd(); }} />
        </div>
      </div>}
      {canBudget && <BudgetBar note={note} />}
    </section>
  );
}

function Tool({ icon, label, keys, onClick, disabled, pressed, ...rest }: { icon: IconName; label: string; keys?: string; onClick: () => void; disabled?: boolean; pressed?: boolean; "data-budget"?: boolean }) {
  return (
    <button className="ib" type="button" aria-label={label} title={keys ? `${label} (${keys})` : label} disabled={disabled} aria-pressed={pressed} onClick={onClick} {...rest}>
      <Icon name={icon} size={17} />
    </button>
  );
}

function Toolbar({ editor, note, touched }: { editor: Editor; note: Note; touched: { current: boolean } }) {
  const noteColors = useStore((s) => s.settings.noteColors);
  const formatOpen = useOverlay((o) => o.menu?.from === "format");
  const pill = useRef<HTMLDivElement>(null);
  const { canUndo, canRedo, check } = useEditorState({
    editor,
    selector: ({ editor: e }) => ({ canUndo: undoDepth(e.state) > 0, canRedo: redoDepth(e.state) > 0, check: formatState(e.state).check }),
  });

  const run = (command: Command) => { command(editor.state, editor.view.dispatch); editor.view.focus(); };
  const add = (command: Command) => {
    if (!touched.current) toLastLine(editor.state, editor.view.dispatch);
    run(command);
  };
  const block = (type: "table" | "drawing", attrs: object) => {
    if (!touched.current) toLastLine(editor.state, editor.view.dispatch);
    editor.view.focus();
    markFresh();
    insertBlock(type, attrs)(editor.state, editor.view.dispatch);
  };

  const color = noteColors ? note.color : 0;
  return (
    <div className={`eh${color ? " tint" : ""}`} data-nc={color} style={{ "--nc": `var(--nc${color})` } as CSSProperties} role="toolbar" aria-label={t("editor_section")}
      onMouseDown={(e) => e.preventDefault()}>
      <div>
        <Back />
        <div className="pl">
          <Tool icon="Undo" label={t("undo")} keys="Ctrl+Z" disabled={!canUndo} onClick={() => run(undo)} />
          <Tool icon="Redo" label={t("redo")} keys="Ctrl+Y" disabled={!canRedo} onClick={() => run(redo)} />
        </div>
      </div>
      <div className="pl" ref={pill}>
        <button className="ib" type="button" data-menu="format" aria-haspopup="true" aria-expanded={formatOpen} aria-label={t("format")} title={t("format")}
          onClick={() => { const at = pill.current!; openMenu({ from: "format", className: "fp", ...under(at, "center"), above: undefined, content: <FormatPanel editor={editor} /> }); }}>
          <span className="aa">Aa</span>
        </button>
        <Tool icon="Checklist" label={t("checklist")} pressed={check} onClick={() => add(toggleChecklist)} />
        <Tool icon="Table" label={t("table")} onClick={() => block("table", { rows: [["", ""], ["", ""]] })} />
        <Tool icon="Nib" label={t("drawing")} onClick={() => block("drawing", { aspect: DEFAULT_ASPECT, strokes: [] })} />
        {!note.locked && <Tool icon="Wallet" label={t("budget")} pressed={note.budget > 0} onClick={() => void openBudget(note)} data-budget />}
      </div>
      <div className="r">
        <div className="pl">
          <Tool icon="Search" label={t("find_in_note")} keys="Ctrl+F" onClick={openFind} />
          <Tool icon="Share" label={t("share")} onClick={() => { const { body } = content(editor); shareDialog(noteTitle(body) ?? t("new_note"), body); }} />
          <button className="ib" type="button" data-menu="more" aria-haspopup="true" aria-label={t("more")} title={t("more")} onClick={(e) => noteMenu(note, under(e.currentTarget, "right"), "more")}><b>⋯</b></button>
        </div>
      </div>
    </div>
  );
}
