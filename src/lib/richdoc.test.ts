import { describe, expect, it } from "vitest";
import { customColor, docJsonOrNull, line, linesFromBody, loadLines, markCode, parseDoc, plainText, toJson, type Line } from "./richdoc";

const sample: Line[] = [
  line("Team offsite"),
  line("Agenda", { style: "heading" }),
  line("Wins", { list: "number", indent: 2 }),
  line("Decide", { marks: [1, 1, 0x31, 0x31, 0x30, 0], list: "dash" }),
  line("Charger", { check: true, quote: true }),
  line("wifi", { style: "mono" }),
  line("", { embed: { type: "table", rows: [["Item", "Cost"], ["Gas", "$62"]] } }),
  line("", { embed: { type: "drawing", aspect: 0.6, strokes: [{ tool: "marker", color: "red", width: 0.045, points: [0.1, 0.2, 0.3, 0.2] }] } }),
  line(""),
];

describe("the note format", () => {
  it("round-trips", () => expect(parseDoc(toJson(sample))).toEqual(sample));

  it("stores marks and colors as separate runs, like Android", () => {
    expect(toJson([line("Decide", { marks: [1, 1, 0x31, 0x31, 0x30, 0] })]))
      .toBe('{"v":1,"blocks":[{"text":"Decide","marks":[[0,4,1]],"colors":[[2,5,3]]}]}');
  });

  it("keeps a plain note plain", () => {
    expect(docJsonOrNull([line("Shop"), line("Milk", { check: false })])).toBeNull();
    expect(docJsonOrNull([line("Shop", { style: "title" })])).not.toBeNull();
  });

  it("reads boxes in a plain body as checklist items", () => {
    const lines = linesFromBody("Shop\n☐ Milk\n☑ Eggs");
    expect(lines.map((l) => [l.text, l.check])).toEqual([["Shop", null], ["Milk", false], ["Eggs", true]]);
    expect(plainText(lines, "Drawing")).toBe("Shop\n☐ Milk\n☑ Eggs");
  });

  it("writes markers, rows and drawings into the plain text", () => {
    expect(plainText(sample, "Drawing")).toBe("Team offsite\nAgenda\n1. Wins\n– Decide\n☑ Charger\nwifi\nItem | Cost\nGas | $62\nDrawing\n");
  });

  it("restarts numbering after any other line", () => {
    const n = (text: string) => line(text, { list: "number" });
    expect(plainText([n("a"), n("b"), line("x"), n("c")], "")).toBe("1. a\n2. b\nx\n1. c");
  });

  it("skips blocks it doesn't know and clamps what is out of range", () => {
    const lines = parseDoc('{"v":2,"blocks":[{"type":"video"},{"text":"Hi","indent":9,"colors":[[0,99,77]],"marks":[[1,2,255]],"style":"huge"}]}')!;
    expect(lines).toEqual([line("Hi", { indent: 4, marks: [markCode(0, 5), markCode(15, 5)] })]);
  });

  it("keeps picked colors", () => {
    const code = markCode(0, customColor(0x8a47bd));
    expect(parseDoc(toJson([line("ab", { marks: [code, 0] })]))![0].marks).toEqual([code, 0]);
  });

  it("pads short table rows", () => {
    expect(parseDoc('{"blocks":[{"type":"table","rows":[["a"],["b","c"]]}]}')![0].embed).toEqual({ type: "table", rows: [["a", ""], ["b", "c"]] });
  });

  it("falls back to the body when the doc can't be read", () => {
    expect(loadLines("Trip", "not json").map((l) => l.text)).toEqual(["Trip"]);
    expect(loadLines("Trip", '{"v":1}').map((l) => l.text)).toEqual(["Trip"]);
  });
});
