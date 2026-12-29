import { Extension, Mark, Node } from "@tiptap/core";
import { history, redo, undo } from "@tiptap/pm/history";
import type { Node as PMNode } from "@tiptap/pm/model";
import { Plugin } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import { ReactNodeViewRenderer } from "@tiptap/react";
import { t } from "../i18n";
import { calcCompletion } from "../lib/calc";
import { findLinks, linkUrl } from "../lib/links";
import { colorHex, DEFAULT_ASPECT, isCustom, plainText } from "../lib/richdoc";
import { backspace, changeIndent, completeSum, convertTypedBoxes, enter, textSlice, toggleCheck, toggleMark, type Command } from "./commands";
import { linesFromDoc } from "./convert";
import { DrawingBlock } from "./DrawingBlock";
import { findPlugin } from "./find";
import { TableBlock } from "./TableBlock";

const Doc = Node.create({ name: "doc", topNode: true, content: "block+" });
const Text = Node.create({ name: "text", group: "inline" });

const LIST_CLASS = { bullet: "li-bullet", dash: "li-dash", number: "li-num" } as const;

/** Attributes travel through the clipboard as data-*, so copying between notes keeps the formatting. */
const attribute = <T>(name: string, fallback: T, read: (value: string) => T) => ({
  default: fallback,
  parseHTML: (el: HTMLElement) => { const v = el.getAttribute(`data-${name}`); return v === null ? fallback : read(v); },
  renderHTML: (attrs: Record<string, unknown>) => (attrs[name] === fallback ? {} : { [`data-${name}`]: String(attrs[name]) }),
});
const json = (name: string, fallback: unknown) => ({
  default: fallback,
  parseHTML: (el: HTMLElement) => JSON.parse(el.getAttribute(`data-${name}`) ?? "null") ?? fallback,
  renderHTML: (attrs: Record<string, unknown>) => ({ [`data-${name}`]: JSON.stringify(attrs[name]) }),
});

const LineNode = Node.create({
  name: "line",
  group: "block",
  content: "text*",
  addAttributes: () => ({
    style: attribute<string | null>("style", null, String),
    list: attribute<string | null>("list", null, String),
    check: attribute<boolean | null>("check", null, (v) => v === "true"),
    quote: attribute("quote", false, (v) => v === "true"),
    indent: attribute("indent", 0, Number),
  }),
  parseHTML: () => [{ tag: "div[data-line]", preserveWhitespace: "full" }],
  renderHTML({ node, HTMLAttributes }) {
    const { style, list, check, quote, indent } = node.attrs;
    const names = ["ln", style && `st-${style}`, list && LIST_CLASS[list as keyof typeof LIST_CLASS], check !== null && "ck", check && "on", quote && "q", indent && `ind${indent}`];
    return ["div", { ...HTMLAttributes, "data-line": "", class: names.filter(Boolean).join(" ") }, 0];
  },
});

const TableNode = Node.create({
  name: "table",
  group: "block",
  atom: true,
  addAttributes: () => ({ rows: json("rows", [["", ""], ["", ""]]) }),
  parseHTML: () => [{ tag: "div[data-table]" }],
  renderHTML: ({ HTMLAttributes }) => ["div", { ...HTMLAttributes, "data-table": "" }],
  addNodeView: () => ReactNodeViewRenderer(TableBlock),
});

const DrawingNode = Node.create({
  name: "drawing",
  group: "block",
  atom: true,
  addAttributes: () => ({ aspect: json("aspect", DEFAULT_ASPECT), strokes: json("strokes", []) }),
  parseHTML: () => [{ tag: "div[data-drawing]" }],
  renderHTML: ({ HTMLAttributes }) => ["div", { ...HTMLAttributes, "data-drawing": "" }],
  addNodeView: () => ReactNodeViewRenderer(DrawingBlock),
});

const mark = (name: string, tag: string) => Mark.create({ name, parseHTML: () => [{ tag }], renderHTML: () => [tag, 0] });

const Color = Mark.create({
  name: "color",
  addAttributes: () => ({
    value: {
      default: 1,
      parseHTML: (el: HTMLElement) => Number(el.getAttribute("data-color")) || 1,
      renderHTML: ({ value }: Record<string, unknown>) => {
        const color = value as number;
        return isCustom(color) ? { "data-color": color, style: `color:${colorHex(color)}` } : { "data-color": color, class: `tc${color}` };
      },
    },
  }),
  parseHTML: () => [{ tag: "span[data-color]" }],
  renderHTML: ({ HTMLAttributes }) => ["span", HTMLAttributes, 0],
});

const linkCache = new WeakMap<PMNode, [number, number][]>();
function linksIn(node: PMNode): [number, number][] {
  let found = linkCache.get(node);
  if (!found) linkCache.set(node, (found = findLinks(node.textContent)));
  return found;
}

function decorate(doc: PMNode, caret: number | null): DecorationSet {
  const out: Decoration[] = [];
  doc.forEach((node, pos, index) => {
    if (node.type.name !== "line") return;
    if (index === 0 && !node.content.size) out.push(Decoration.node(pos, pos + node.nodeSize, { class: "ph", "data-ph": t("style_title") }));
    for (const [from, to] of linksIn(node)) {
      out.push(Decoration.inline(pos + 1 + from, pos + 1 + to, { class: "lk", title: t("open_link_hint"), "data-url": linkUrl(node.textContent.slice(from, to)) }));
    }
    const column = caret === null ? -1 : caret - pos - 1;
    if (column < 0 || column > node.content.size) return;
    const answer = calcCompletion(node.textContent, column);
    if (answer !== null) {
      out.push(Decoration.widget(caret!, () => {
        const el = document.createElement("span");
        el.className = "calc";
        el.textContent = answer;
        return el;
      }, { side: 1, key: `calc${answer}` }));
    }
  });
  return DecorationSet.create(doc, out);
}

/** How far into a checklist line its box reaches, from the line's left edge. */
const BOX_WIDTH = 22;
const QUOTE_INSET = 14;

const Behavior = Extension.create<{ openLink: (url: string) => void }>({
  name: "behavior",
  priority: 1000,
  addOptions: () => ({ openLink: () => {} }),

  addKeyboardShortcuts() {
    const run = (command: Command) => () => { command(this.editor.state, this.editor.view.dispatch); return true; };
    const maybe = (command: Command) => () => command(this.editor.state, this.editor.view.dispatch);
    return {
      Enter: run(enter), "Shift-Enter": run(enter), "Mod-Enter": run(enter),
      Backspace: maybe(backspace), "Shift-Backspace": maybe(backspace),
      Tab: run(changeIndent(1)), "Shift-Tab": run(changeIndent(-1)),
      "Mod-b": run(toggleMark("bold")), "Mod-i": run(toggleMark("italic")), "Mod-u": run(toggleMark("underline")), "Mod-Shift-x": run(toggleMark("strike")),
      "Mod-z": run(undo), "Mod-y": run(redo), "Mod-Shift-z": run(redo),
    };
  },

  addProseMirrorPlugins() {
    const { openLink } = this.options;
    return [
      history({ depth: 100, newGroupDelay: 1500 }),
      findPlugin(),
      new Plugin({
        appendTransaction: (trs, _, state) => (trs.some((tr) => tr.docChanged) ? convertTypedBoxes(state) : null),
        props: {
          decorations: (state) => decorate(state.doc, state.selection.empty ? state.selection.from : null),
          handleTextInput: (view, _from, _to, text) => text === " " && completeSum(view.state, view.dispatch),
          clipboardTextSerializer: (slice) => {
            const lines = linesFromDoc(this.editor.schema.topNodeType.create(null, slice.content));
            return lines.length === 1 && !lines[0].embed ? lines[0].text : plainText(lines, t("drawing"));
          },
          handlePaste: (view, event) => {
            const data = event.clipboardData;
            if (!data || data.getData("text/html").includes("data-pm-slice")) return false;
            const text = data.getData("text/plain");
            if (text) view.dispatch(view.state.tr.replaceSelection(textSlice(view.state, text)).scrollIntoView().setMeta("uiEvent", "paste"));
            return true;
          },
          handleDOMEvents: {
            mousedown: (view, event) => {
              const line = (event.target as HTMLElement).closest<HTMLElement>(".ln.ck");
              if (!line || !view.editable || event.button !== 0) return false;
              const inset = line.classList.contains("q") ? QUOTE_INSET : 0;
              if (event.clientX - line.getBoundingClientRect().left - inset > BOX_WIDTH) return false;
              event.preventDefault();
              return toggleCheck(view.posAtDOM(line, 0) - 1)(view.state, view.dispatch);
            },
            click: (_, event) => {
              const url = (event.target as HTMLElement).closest<HTMLElement>("[data-url]")?.dataset.url;
              if (!url || !(event.ctrlKey || event.metaKey)) return false;
              event.preventDefault();
              openLink(url);
              return true;
            },
          },
        },
      }),
    ];
  },
});

export const extensions = (openLink: (url: string) => void) => [
  Doc, Text, LineNode, TableNode, DrawingNode,
  mark("bold", "strong"), mark("italic", "em"), mark("underline", "u"), mark("strike", "s"), Color,
  Behavior.configure({ openLink }),
];
