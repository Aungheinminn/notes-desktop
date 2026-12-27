import type { InkColor, Stroke } from "../lib/richdoc";

export const PEN_WIDTH = 0.01;
export const MARKER_WIDTH = 0.045;
export const ERASER_RADIUS = 0.035;
const MARKER_ALPHA = 0.35;

export const inkCss: Record<InkColor, string> = { accent: "var(--accent)", ink: "var(--fg)", red: "var(--ink-red)", green: "var(--ink-green)" };

export function paint(canvas: HTMLCanvasElement, strokes: Stroke[]) {
  const c = canvas.getContext("2d");
  if (!c) return;
  const style = getComputedStyle(canvas);
  const w = canvas.width;
  c.clearRect(0, 0, w, canvas.height);
  c.lineCap = c.lineJoin = "round";
  for (const { tool, color, width, points: p } of strokes) {
    c.globalAlpha = tool === "marker" ? MARKER_ALPHA : 1;
    c.lineWidth = width * w;
    c.strokeStyle = style.getPropertyValue(inkCss[color].slice(4, -1));
    c.beginPath();
    c.moveTo(p[0] * w, p[1] * w);
    // Curving through the midpoints rounds off the corners between sampled points.
    for (let i = 2; i + 3 < p.length; i += 2) c.quadraticCurveTo(p[i] * w, p[i + 1] * w, ((p[i] + p[i + 2]) / 2) * w, ((p[i + 1] + p[i + 3]) / 2) * w);
    c.lineTo(p[p.length - 2] * w, p[p.length - 1] * w);
    c.stroke();
  }
  c.globalAlpha = 1;
}

function distance(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const [dx, dy] = [bx - ax, by - ay];
  const length = dx * dx + dy * dy;
  const at = length === 0 ? 0 : Math.min(Math.max(((px - ax) * dx + (py - ay) * dy) / length, 0), 1);
  return Math.hypot(ax + at * dx - px, ay + at * dy - py);
}

/** Whether an eraser at (x, y) touches the stroke; everything in canvas-width fractions. */
export function strokeHit(stroke: Stroke, x: number, y: number, radius = ERASER_RADIUS): boolean {
  const reach = radius + stroke.width / 2;
  const p = stroke.points;
  if (p.length === 2) return Math.hypot(p[0] - x, p[1] - y) <= reach;
  for (let i = 0; i + 3 < p.length; i += 2) if (distance(x, y, p[i], p[i + 1], p[i + 2], p[i + 3]) <= reach) return true;
  return false;
}
