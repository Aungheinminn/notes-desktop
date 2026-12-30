import { getSchema } from "@tiptap/core";
import { history, redo, undo } from "@tiptap/pm/history";
import { Node } from "@tiptap/pm/model";
import { EditorState, TextSelection, type Transaction } from "@tiptap/pm/state";
import { afterEach, describe, expect, it } from "vitest";
import type { Payment } from "../api";
import { setLang } from "../i18n";
import { BOLD, ITALIC, line, linesFromBody, plainText, type Line } from "../lib/richdoc";
import { cleanPaymentName, itemAtCaret, itemPays, renamePaidItem, tickPaidItem, writeBudgetLine, type Item } from "./budget";
import { linesFromDoc, linesToContent } from "./convert";
import { extensions } from "./schema";

const schema = getSchema(extensions(() => {}));
const open = (note: string | Line[]) =>
  EditorState.create({ doc: Node.fromJSON(schema, linesToContent(typeof note === "string" ? linesFromBody(note) : note)), plugins: [history()] });
const body = (s: EditorState) => plainText(linesFromDoc(s.doc), "Drawing");

/** Where line `index` starts, before its opening. */
function lineStart(s: EditorState, index: number): number {
  let at = 0;
  for (let i = 0; i < index; i++) at += s.doc.child(i).nodeSize;
  return at;
}
const caret = (s: EditorState, index: number, offset: number) => s.apply(s.tr.setSelection(TextSelection.create(s.doc, lineStart(s, index) + 1 + offset)));
const pay = (name: string, amount = 1, uid = name): Payment => ({ uid, name, amount, walletUid: "default", timestamp: 1 });
const after = (s: EditorState, tr: Transaction | null) => (tr ? body(s.apply(tr)) : null);

const write = (note: string, budget = 30_000_000) => { const s = open(note); return after(s, writeBudgetLine(s, budget)); };
const tick = (note: string, name: string, from?: [index: number, name: string]) => {
  const s = open(note);
  const item: Item | null = from ? { pos: lineStart(s, from[0]), name: from[1] } : null;
  return after(s, tickPaidItem(s, name, item));
};
const rename = (note: string, was: string, name: string, ...others: Payment[]) => { const s = open(note); return after(s, renamePaidItem(s, was, name, others)); };

afterEach(() => setLang("en"));

describe("the budget line", () => {
  it("goes under the title", () => {
    expect(write("Trip\nLeave Friday")).toBe("Trip\nBudget: 300,000\nLeave Friday");
    expect(write("\nTrip")).toBe("\nTrip\nBudget: 300,000");
  });
  it("brings an empty item to a note with nothing in it", () => expect(write("")).toBe("\nBudget: 300,000\n☐ "));
  it("is replaced in either language", () => {
    expect(write("Trip\nHotel\nBudget: 5,000 ")).toBe("Trip\nHotel\nBudget: 300,000");
    expect(write("Trip\nဘတ်ဂျက်: 5,000")).toBe("Trip\nBudget: 300,000");
    setLang("my");
    expect(write("Trip\nBudget: 5,000")).toBe("Trip\nဘတ်ဂျက်: 300,000");
  });
  it("is never the title, an item or other text", () => {
    expect(write("Budget: 5,000")).toBe("Budget: 5,000\nBudget: 300,000");
    expect(write("Trip\n☐ Budget: 5,000")).toBe("Trip\nBudget: 300,000\n☐ Budget: 5,000");
    expect(write("Trip\nBudget: 5,000 each")).toBe("Trip\nBudget: 300,000\nBudget: 5,000 each");
  });
  it("leaves the look of every line alone, and the caret in its text", () => {
    const bold = line("Trip", { marks: [BOLD, BOLD, BOLD, BOLD], style: "title" });
    const hotel = line("Hotel", { marks: new Array<number>(5).fill(ITALIC), check: false, indent: 1 });
    const s = caret(open([bold, hotel]), 1, 2);
    const next = s.apply(writeBudgetLine(s, 100));
    expect(linesFromDoc(next.doc)).toEqual([bold, line("Budget: 1"), hotel]);
    expect(next.selection.from).toBe(lineStart(next, 2) + 1 + 2);

    const styled = open([bold, line("Budget: 1", { marks: new Array<number>(9).fill(BOLD), quote: true })]);
    expect(linesFromDoc(styled.apply(writeBudgetLine(styled, 2_000)).doc)[1]).toEqual(line("Budget: 20", { marks: new Array<number>(10).fill(BOLD), quote: true }));
  });
});

it("undo takes one change out and redo puts it back", () => {
  let s = open("Trip\n☐ Hotel");
  const dispatch = (tr: Transaction) => { s = s.apply(tr); };
  dispatch(writeBudgetLine(s, 100));
  dispatch(tickPaidItem(s, "Inn", { pos: lineStart(s, 2), name: "Hotel" }));
  expect(body(s)).toBe("Trip\nBudget: 1\n☑ Inn");
  undo(s, dispatch);
  expect(body(s)).toBe("Trip\nBudget: 1\n☐ Hotel");
  undo(s, dispatch);
  expect(body(s)).toBe("Trip\n☐ Hotel");
  redo(s, dispatch);
  redo(s, dispatch);
  expect(body(s)).toBe("Trip\nBudget: 1\n☑ Inn");
});

it("items show what was paid, or an Add button", () => {
  const s = open("Trip\n☑ Hotel \n☐ Food\n☑ Bus\n☐ \n☐ Hotel\nHotel");
  const shown = itemPays(s.doc, [pay("Hotel", 100, "a"), pay("Hotel", 200, "b"), pay("hotel", 5)]);
  expect(shown.map((i) => [i.pos, i.name, i.paid.map((p) => p.uid)])).toEqual([
    [lineStart(s, 1), "Hotel", ["a", "b"]], [lineStart(s, 2), "Food", []], [lineStart(s, 5), "Hotel", ["a", "b"]],
  ]);
});

it("only an unpaid item under the caret is filled in", () => {
  const s = open("Trip\n☐ Hotel\n☐ Food\n☐ ");
  expect(itemAtCaret(caret(s, 2, 2), [pay("Hotel")])).toEqual({ pos: lineStart(s, 2), name: "Food" });
  expect(itemAtCaret(caret(s, 1, 2), [pay("Hotel")])).toBeNull();
  expect(itemAtCaret(caret(s, 0, 2), [])).toBeNull();
  expect(itemAtCaret(caret(s, 3, 0), [])).toBeNull();
});

describe("a new expense", () => {
  it("names and ticks the item it came from, also when that moved", () => {
    expect(tick("Trip\n☐ Food\n☐ Bus", "Lunch", [1, "Food"])).toBe("Trip\n☑ Lunch\n☐ Bus");
    expect(tick("Trip\nNew\n☐ Food", "Food", [1, "Food"])).toBe("Trip\nNew\n☑ Food");
  });
  it("finds its place without one", () => {
    expect(tick("Trip\n☐ \n☐ Bus", "Bus")).toBe("Trip\n☐ \n☑ Bus");
    expect(tick("Trip\n☑ Food\n☐ ", "Bus")).toBe("Trip\n☑ Food\n☑ Bus");
    expect(tick("Trip\n☐ Food\nEnd", "Bus")).toBe("Trip\n☐ Food\n☑ Bus\nEnd");
    expect(tick("Trip\nBudget: 5\nEnd", "Bus")).toBe("Trip\nBudget: 5\n☑ Bus\nEnd");
    expect(tick("Trip\nEnd\n", "Bus")).toBe("Trip\nEnd\n☑ Bus\n");
  });
  it("goes after a table at the end", () => {
    const table = line("", { embed: { type: "table", rows: [["a"]] } });
    const s = open([line("Trip"), table, line("")]);
    expect(linesFromDoc(s.apply(tickPaidItem(s, "Bus", null)).doc)).toEqual([line("Trip"), table, line("Bus", { check: true }), line("")]);
  });
  it("keeps the item's own look", () => {
    const s = open([line("Trip"), line("Food", { marks: new Array<number>(4).fill(BOLD), check: false, indent: 2 })]);
    const next = linesFromDoc(s.apply(tickPaidItem(s, "Lunch", { pos: lineStart(s, 1), name: "Food" })).doc);
    expect(next[1]).toEqual(line("Lunch", { marks: new Array<number>(5).fill(BOLD), check: true, indent: 2 }));
  });
});

it("renaming a payment renames its item", () => {
  expect(rename("Trip\n☑ Hotel", "Hotel", "Inn")).toBe("Trip\n☑ Inn");
  expect(rename("Trip\n☐ Hotel", "Hotel", "Inn")).toBe("Trip\n☐ Inn");
  expect(rename("Trip\n☑ Hotel", "Hotel", "Hotel")).toBeNull();
  expect(rename("Trip\n☑ Hotel\n☐ Inn", "Hotel", "Inn")).toBeNull();
  expect(rename("Trip", "Hotel", "Inn")).toBeNull();
  expect(rename("Trip\n☑ Hotel", "Hotel", "Inn", pay("Hotel"))).toBe("Trip\n☑ Hotel\n☑ Inn");
});

it("a payment's name fits on one line", () => expect(cleanPaymentName(" a\nb\0￼ ")).toBe("a b"));
