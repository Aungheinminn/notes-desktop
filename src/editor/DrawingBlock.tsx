import { NodeViewWrapper, type NodeViewProps } from "@tiptap/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { t } from "../i18n";
import { INK_COLORS, quantize, type InkColor, type Stroke } from "../lib/richdoc";
import { useStore } from "../store";
import { Icon, type IconName } from "../ui/Icon";
import { removeBlock, takeFresh } from "./blocks";
import { inkCss, MARKER_WIDTH, paint, PEN_WIDTH, strokeHit } from "./ink";

type Tool = "pen" | "marker" | "eraser";
const TOOLS: [Tool, IconName][] = [["pen", "Pen"], ["marker", "Marker"], ["eraser", "Eraser"]];

export function DrawingBlock({ node, editor, getPos, updateAttributes, deleteNode }: NodeViewProps) {
  const strokes = node.attrs.strokes as Stroke[];
  const aspect = node.attrs.aspect as number;
  const wrapper = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  /** What is on the canvas while a stroke is being drawn or erased; it only joins the note when the pen lifts. */
  const live = useRef<Stroke[] | null>(null);
  const [open, setOpen] = useState(() => editor.isEditable && takeFresh() && strokes.length === 0);
  const [tool, setTool] = useState<Tool>("pen");
  const [ink, setInk] = useState<InkColor>("accent");
  const theme = useStore((s) => s.dark);

  const draw = useCallback(() => { if (canvas.current) paint(canvas.current, live.current ?? strokes); }, [strokes]);
  useLayoutEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const fit = () => {
      const width = Math.round(el.clientWidth * devicePixelRatio);
      if (!width) return;
      el.width = width;
      el.height = Math.round(width * aspect);
      draw();
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(el);
    return () => observer.disconnect();
  }, [aspect, draw, theme]);

  const done = useCallback(() => {
    setOpen(false);
    if (!strokes.length) deleteNode();
  }, [strokes, deleteNode]);
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => { if (!wrapper.current?.contains(e.target as globalThis.Node)) done(); };
    const escape = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); done(); } };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", escape);
    };
  }, [open, done]);

  const point = (e: PointerEvent | ReactPointerEvent): [number, number] => {
    const box = canvas.current!.getBoundingClientRect();
    const clamp = (v: number, max: number) => quantize(Math.min(Math.max(v, 0), max));
    return [clamp((e.clientX - box.left) / box.width, 1), clamp((e.clientY - box.top) / box.width, aspect)];
  };
  const onPointerDown = (e: ReactPointerEvent) => {
    if (!editor.isEditable || e.button !== 0) return;
    e.preventDefault();
    if (!open) return setOpen(true);
    canvas.current!.setPointerCapture(e.pointerId);
    live.current = tool === "eraser" ? strokes
      : [...strokes, { tool, color: ink, width: tool === "marker" ? MARKER_WIDTH : PEN_WIDTH, points: [] }];
    track(e.nativeEvent);
  };
  const track = (e: PointerEvent) => {
    if (!live.current) return;
    for (const step of e.getCoalescedEvents?.().length ? e.getCoalescedEvents() : [e]) {
      const [x, y] = point(step);
      if (tool === "eraser") live.current = live.current.filter((s) => !strokeHit(s, x, y));
      else live.current.at(-1)!.points.push(x, y);
    }
    draw();
  };
  const onPointerUp = () => {
    const drawn = live.current;
    live.current = null;
    if (drawn && (tool !== "eraser" || drawn.length !== strokes.length)) updateAttributes({ strokes: drawn });
  };

  return (
    <NodeViewWrapper className={`blk drw${open ? " act" : ""}`} ref={wrapper}>
      <canvas ref={canvas} style={{ aspectRatio: 1 / aspect }} role="img" aria-label={t("drawing")}
        onPointerDown={onPointerDown} onPointerMove={(e) => track(e.nativeEvent)} onPointerUp={onPointerUp} onPointerCancel={onPointerUp} />
      {open && (
        <div className="ctl" onMouseDown={(e) => e.preventDefault()}>
          {TOOLS.map(([k, icon]) => (
            <button key={k} className="ib" type="button" aria-pressed={tool === k} aria-label={t(k)} title={t(k)} onClick={() => setTool(k)}><Icon name={icon} size={16} /></button>
          ))}
          {INK_COLORS.map((k) => (
            <button key={k} className="ink" type="button" aria-pressed={ink === k} aria-label={t(`ink_${k}`)} title={t(`ink_${k}`)} style={{ background: inkCss[k] }}
              onClick={() => { setInk(k); if (tool === "eraser") setTool("pen"); }} />
          ))}
          <button className="ib" type="button" aria-label={t("undo_stroke")} title={t("undo_stroke")} disabled={!strokes.length}
            onClick={() => updateAttributes({ strokes: strokes.slice(0, -1) })}><Icon name="Undo" size={16} /></button>
          <button className="ib" type="button" aria-label={t("delete_drawing")} title={t("delete_drawing")}
            onClick={() => (strokes.length ? removeBlock(editor, getPos(), t("drawing_deleted")) : deleteNode())}><Icon name="Delete" size={16} /></button>
          <button className="btn pri end" type="button" onClick={done}>{t("done")}</button>
        </div>
      )}
    </NodeViewWrapper>
  );
}
