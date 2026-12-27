import { getSchema } from "@tiptap/core";
import { history, undo } from "@tiptap/pm/history";
import { Node } from "@tiptap/pm/model";
import { EditorState, TextSelection } from "@tiptap/pm/state";
import { describe, expect, it } from "vitest";
import { BOLD, line, type Line } from "../lib/richdoc";
import {
  backspace, changeIndent, completeSum, convertTypedBoxes, enter, formatState, insertBlock, setStyle, setTextColor, textSlice, toggleChecklist, toggleList, toggleMark, toggleQuote,
  toLastLine, type Command,
} from "./commands";
import { linesFromDoc, linesToContent } from "./convert";
import { extensions } from "./schema";

const schema = getSchema(extensions(() => {}));

/** Offsets count each line's text plus one for its break, like the Android tests. */
function position(state: EditorState, offset: number): number {
  let left = offset;
  let found = -1;
  state.doc.forEach((node, pos) => {
    if (found >= 0) return;
    const size = node.type.name === "line" ? node.content.size : 1;
    if (left <= size) found = pos + 1 + (node.type.name === "line" ? left : 0);
    left -= size + 1;
  });
  return found;
}

function open(lines: Line[], from: number, to = from): EditorState {
  const state = EditorState.create({ doc: Node.fromJSON(schema, linesToContent(lines)), plugins: [history()] });
  return state.apply(state.tr.setSelection(TextSelection.create(state.doc, position(state, from), position(state, to))));
}
function run(state: EditorState, ...commands: Command[]): EditorState {
  for (const command of commands) command(state, (tr) => { state = state.apply(tr); });
  return state;
}
const lines = (s: EditorState) => linesFromDoc(s.doc);
const texts = (s: EditorState) => lines(s).map((l) => l.text);
const table = line("", { embed: { type: "table", rows: [["a"]] } });

it("notes survive the trip through the editor", () => {
  const all = [line("Trip", { marks: [1, 0, 0x32, 8] }), line("Pack", { check: true, indent: 1 }), table, line("End", { style: "mono", quote: true })];
  expect(lines(open(all, 0))).toEqual(all);
});

describe("enter", () => {
  it("carries a checklist on, unticked", () => {
    const s = run(open([line("Shop"), line("Milk", { check: true })], 9), enter);
    expect(lines(s)[2]).toEqual(line("", { check: false }));
  });
  it("ends a list on an empty item", () => expect(lines(run(open([line("Shop"), line("", { list: "bullet" })], 5), enter))).toEqual([line("Shop"), line("")]));
  it("keeps quote, indent and monospace but drops a heading", () => {
    expect(lines(run(open([line("Shop"), line("x", { style: "mono", quote: true, indent: 2 })], 6), enter))[2]).toEqual(line("", { style: "mono", quote: true, indent: 2 }));
    expect(lines(run(open([line("Shop"), line("x", { style: "heading" })], 6), enter))[2]).toEqual(line(""));
  });
  it("carries on a typed bullet, then takes it away", () => {
    const s = run(open([line("Shop"), line("- milk")], 11), enter);
    expect(texts(s)).toEqual(["Shop", "- milk", "- "]);
    expect(texts(run(s, enter))).toEqual(["Shop", "- milk", ""]);
  });
  it("splits a line in the middle", () => expect(texts(run(open([line("Shop")], 2), enter))).toEqual(["Sh", "op"]));
});

describe("backspace at the start of a line", () => {
  it("takes off one thing at a time before joining", () => {
    let s = open([line("Shop"), line("x", { check: false, indent: 1, quote: true })], 5);
    s = run(s, backspace);
    expect(lines(s)[1]).toEqual(line("x", { indent: 1, quote: true }));
    s = run(s, backspace);
    expect(lines(s)[1]).toEqual(line("x", { quote: true }));
    s = run(s, backspace, backspace);
    expect(texts(s)).toEqual(["Shopx"]);
  });
  it("never joins text to a table", () => {
    expect(lines(run(open([line("Shop"), table, line("x")], 7), backspace))).toEqual([line("Shop"), table, line("x")]);
    expect(lines(run(open([line("Shop"), table, line(""), line("x")], 7), backspace))).toEqual([line("Shop"), table, line("x")]);
  });
  it("leaves the rest to the editor", () => expect(backspace(open([line("Shop")], 2))).toBe(false));
});

describe("formatting", () => {
  it("works on the whole line when nothing is selected", () => expect(lines(run(open([line("Shop")], 2), toggleMark("bold")))[0].marks).toEqual([1, 1, 1, 1]));
  it("clears a mark only when all of the selection has it", () => {
    const s = run(open([line("Shop", { marks: [1, 0, 0, 0] })], 0, 2), toggleMark("bold"));
    expect(lines(s)[0].marks).toEqual([1, 1, 0, 0]);
    expect(lines(run(s, toggleMark("bold")))[0].marks).toEqual([0, 0, 0, 0]);
  });
  it("waits for typing on an empty line", () => expect(formatState(run(open([line("Shop"), line("")], 5), toggleMark("bold"))).marks).toBe(BOLD));
  it("replaces a color, and clears the one already shown", () => {
    const s = run(open([line("Shop")], 0, 4), setTextColor(2), setTextColor(3));
    expect(formatState(s).color).toBe(3);
    expect(formatState(run(s, setTextColor(3))).color).toBe(0);
  });
  it("doesn't store a style that is the line's default", () => {
    expect(lines(run(open([line("Shop")], 0), setStyle("title"), setStyle("subheading")))[0].style).toBeNull();
    expect(lines(run(open([line("Shop")], 0), setStyle("body")))[0].style).toBe("body");
  });
  it("a line is never a list and a checklist at once", () => {
    const s = run(open([line("a"), line("b")], 0, 3), toggleChecklist, toggleList("number"));
    expect(lines(s)).toEqual([line("a", { list: "number" }), line("b", { list: "number" })]);
    expect(lines(run(s, toggleChecklist))).toEqual([line("a", { check: false }), line("b", { check: false })]);
  });
  it("a typed bullet becomes the box", () => expect(lines(run(open([line("a"), line("- b"), line("- c")], 2, 8), toggleChecklist))).toEqual([line("a"), line("b", { check: false }), line("c", { check: false })]));
  it("indents up to four times", () => {
    const deep = run(open([line("a")], 0), ...new Array(6).fill(changeIndent(1)));
    expect(lines(deep)[0].indent).toBe(4);
    expect(lines(run(deep, changeIndent(-1), toggleQuote))[0]).toEqual(line("a", { indent: 3, quote: true }));
  });
});

describe("tables and drawings", () => {
  const rows = { rows: [["", ""]] };
  const block = line("", { embed: { type: "table", ...rows } });
  it("goes after a line with text, with a line to type on", () => expect(lines(run(open([line("Shop")], 2), insertBlock("table", rows)))).toEqual([line("Shop"), block, line("")]));
  it("takes the place of an empty line, but never the title", () => {
    expect(lines(run(open([line("Shop"), line(""), line("x")], 5), insertBlock("table", rows)))).toEqual([line("Shop"), block, line("x")]);
    expect(lines(run(open([line("")], 0), insertBlock("table", rows)))).toEqual([line(""), block, line("")]);
  });
  it("undo takes it out again", () => {
    let s = run(open([line("Shop")], 4), insertBlock("table", rows));
    undo(s, (tr) => { s = s.apply(tr); });
    expect(lines(s)).toEqual([line("Shop")]);
  });
});

describe("typing helpers", () => {
  it("space answers a sum", () => expect(texts(run(open([line("3+4=")], 4), completeSum))).toEqual(["3+4=7"]));
  it("pasted lines join onto the text around them", () => {
    const s = open([line("Shop!", { style: "title" })], 4);
    expect(lines(s.apply(s.tr.replaceSelection(textSlice(s, "ping\r\nmilk\neggs"))))).toEqual([line("Shopping", { style: "title" }), line("milk"), line("eggs!")]);
  });
  it("typed boxes become checklist items", () => {
    const s = open([line("Shop"), line("☐ milk"), line("☑ eggs")], 0);
    expect(lines(s.apply(convertTypedBoxes(s)!))).toEqual([line("Shop"), line("milk", { check: false }), line("eggs", { check: true })]);
  });
  it("a tool used before the note is clicked never touches the title", () => {
    expect(lines(run(open([line("Shop")], 0), toLastLine, toggleChecklist))).toEqual([line("Shop"), line("", { check: false })]);
    expect(lines(run(open([line("Shop"), line("")], 0), toLastLine, toggleChecklist))).toEqual([line("Shop"), line("", { check: false })]);
  });
});
