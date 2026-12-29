import { redo, undo } from "@tiptap/pm/history";
import { NodeViewWrapper, useEditorState, type NodeViewProps } from "@tiptap/react";
import { useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { t } from "../i18n";
import { Icon } from "../ui/Icon";
import { lineAfter } from "./commands";
import { removeBlock, takeFresh } from "./blocks";
import { foundCells } from "./find";

export function TableBlock({ node, editor, getPos, updateAttributes }: NodeViewProps) {
  const rows = node.attrs.rows as string[][];
  const wrapper = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState(false);
  // Not from the node view's decorations: Tiptap doesn't draw it again when only those change.
  const found = useEditorState({ editor, selector: ({ editor: e }) => foundCells(e.state, getPos()) });
  const cell = useRef({ row: rows.length - 1, column: rows[0].length - 1 });
  /** A cell to focus once the row or column holding it has been drawn. */
  const next = useRef<{ row: number; column: number } | null>(null);

  const focus = (row: number, column: number) =>
    wrapper.current?.querySelector<HTMLTextAreaElement>(`textarea[data-cell="${row}-${column}"]`)?.focus();

  useEffect(() => {
    if (takeFresh()) focus(0, 0);
  }, []);
  useEffect(() => {
    if (!next.current) return;
    focus(next.current.row, next.current.column);
    next.current = null;
  }, [rows]);

  const addRow = (after = cell.current.row) => {
    next.current = { row: after + 1, column: 0 };
    updateAttributes({ rows: rows.toSpliced(after + 1, 0, rows[0].map(() => "")) });
  };
  const addColumn = () => {
    const after = cell.current.column;
    next.current = { row: cell.current.row, column: after + 1 };
    updateAttributes({ rows: rows.map((r) => r.toSpliced(after + 1, 0, "")) });
  };
  const edit = (row: number, column: number, text: string) => {
    const clean = text.replace(/\r?\n/g, " ");
    updateAttributes({ rows: rows.map((r, i) => (i === row ? r.with(column, clean) : r)) });
  };

  const mark = (row: number, column: number) => {
    const current: boolean | undefined = found[`${row}-${column}`];
    return current === undefined ? undefined : current ? "fd cur" : "fd";
  };

  const onKeyDown = (e: KeyboardEvent, row: number, column: number) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (mod && (key === "z" || key === "y")) {
      e.preventDefault();
      (key === "y" || e.shiftKey ? redo : undo)(editor.state, editor.view.dispatch);
    } else if (e.key === "Tab") {
      e.preventDefault();
      const columns = rows[0].length;
      const to = row * columns + column + (e.shiftKey ? -1 : 1);
      if (to >= rows.length * columns) addRow(row);
      else if (to >= 0) focus(Math.floor(to / columns), to % columns);
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      if (row + 1 < rows.length) return focus(row + 1, column);
      const pos = getPos();
      if (pos !== undefined) lineAfter(pos)(editor.state, editor.view.dispatch);
      editor.view.focus();
    }
  };

  return (
    <NodeViewWrapper className="blk tbl" ref={wrapper}
      onFocus={() => setActive(true)}
      onBlur={(e: FocusEvent) => { if (!wrapper.current?.contains(e.relatedTarget)) setActive(false); }}>
      <div className="ts">
        <table>
          <tbody>
            {rows.map((r, row) => (
              <tr key={row}>
                {r.map((text, column) => (
                  <td key={column} className={mark(row, column)}>
                    <textarea rows={1} value={text} placeholder=" " readOnly={!editor.isEditable} spellCheck={false} data-cell={`${row}-${column}`}
                      aria-label={t("table_cell", row + 1, column + 1)}
                      onFocus={() => { cell.current = { row, column }; }}
                      onChange={(e) => edit(row, column, e.target.value)}
                      onKeyDown={(e) => onKeyDown(e, row, column)} />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {active && editor.isEditable && (
        <div className="ctl" onMouseDown={(e) => e.preventDefault()}>
          <button className="btn" type="button" title={t("add_row_description")} onClick={() => addRow()}><Icon name="Plus" size={13} />{t("add_row")}</button>
          <button className="btn" type="button" title={t("add_column_description")} onClick={addColumn}><Icon name="Plus" size={13} />{t("add_column")}</button>
          <button className="btn dan end" type="button" onClick={() => removeBlock(editor, getPos(), t("table_deleted"))}>{t("delete_table")}</button>
        </div>
      )}
    </NodeViewWrapper>
  );
}
