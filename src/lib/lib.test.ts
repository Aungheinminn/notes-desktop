import { describe, expect, it } from "vitest";
import type { Note } from "../api";
import { calcCompletion, calcResult } from "./calc";
import { findLinks } from "./links";
import { arrange, cardDate, daysLeft, highlight, inView, searchPreview, syncAgo, titleColors } from "./notes";

const atEnd = (s: string) => calcResult(s, s.length);

describe("sums", () => {
  it.each([
    ["3+4=", "7"], ["12 × 3 =", "36"], ["10÷4=", "2.5"], ["2+3*4=", "14"], ["(2+3)*4=", "20"], ["50%=", "0.5"], ["200*10%=", "20"], ["10%3=", "1"],
    ["-2+5=", "3"], ["0.1+0.2=", "0.3"], ["Total 5+5=", "10"], ["1000000*1000000*1000000*1000000=", "1000000000000000000000000"], ["1/8000000=", "0.000000125"],
  ])("%s gives %s", (sum, answer) => expect(atEnd(sum)).toBe(answer));

  it.each(["abc3+4=", "-5=", "5=", "3+=", "1/0=", "1.2.3+1=", "3+4"])("%s isn't a sum", (text) => expect(atEnd(text)).toBeNull());

  it("matches the spacing before the equals sign", () => {
    expect(calcCompletion("3+4=", 4)).toBe("7");
    expect(calcCompletion("3 + 4 =", 7)).toBe(" 7");
  });
  it("only answers at the end of the sum", () => expect(calcResult("3+4=x", 4)).toBeNull());
});

describe("links", () => {
  const found = (s: string) => findLinks(s).map(([a, b]) => s.slice(a, b));
  it("finds addresses without the punctuation around them", () => {
    expect(found("See https://a.io/x?y=1, or (www.b.com).")).toEqual(["https://a.io/x?y=1", "www.b.com"]);
    expect(found("wiki.org/A_(b) example.com!")).toEqual(["wiki.org/A_(b)", "example.com"]);
  });
  it("leaves emails and file names alone", () => expect(found("mia@example.com notes.txt")).toEqual([]));
});

const DAY = 86_400_000;
const now = new Date(2026, 11, 27, 12).getTime();
const note = (id: number, daysBack: number, rest: Partial<Note> = {}): Note => ({
  id, folderId: 1, body: `Note ${id}`, doc: null, createdAt: now - daysBack * DAY, updatedAt: now - daysBack * DAY, pinned: false, deletedAt: null, color: 0, priority: false, budget: 0, locked: false, labels: [], ...rest,
});

describe("lists", () => {
  const notes = [note(1, 0), note(2, 1), note(3, 6), note(4, 7), note(5, 45), note(6, 400), note(7, 3, { pinned: true })];
  const names = (sort: "EDITED" | "TITLE", groupByDate: boolean) => arrange(notes, { sort, groupByDate }, now).map((s) => [s.label, s.notes.map((n) => n.id)]);

  it("groups by date with pinned notes first", () => {
    expect(names("EDITED", true)).toEqual([["Pinned", [7]], ["Today", [1]], ["Yesterday", [2]], ["Previous 7 Days", [3]], ["Previous 30 Days", [4]], ["November", [5]], ["2025", [6]]]);
  });
  it("puts everything under Notes when sorted by title", () => expect(names("TITLE", true)).toEqual([["Pinned", [7]], ["Notes", [1, 2, 3, 4, 5, 6]]]));
  it("dates cards the way Android does", () => {
    expect([1, 3, 45, 400].map((d) => cardDate(now - d * DAY, now))).toEqual(["Yesterday", "Thursday", "Nov 12", "Nov 22, 2025"]);
  });
  it("filters by folder and label, and keeps deleted and locked notes apart", () => {
    const all = [note(1, 0, { folderId: 2 }), note(2, 0, { labels: [9] }), note(3, 0, { deletedAt: now }), note(4, 0, { locked: true, labels: [9] })];
    expect(inView(all, { t: "list" }).map((n) => n.id)).toEqual([1, 2]);
    expect(inView(all, { t: "list", folder: 2 }).map((n) => n.id)).toEqual([1]);
    expect(inView(all, { t: "list", label: 9 }).map((n) => n.id)).toEqual([2]);
    expect(inView(all, { t: "deleted" }).map((n) => n.id)).toEqual([3]);
    expect(inView(all, { t: "locked" }).map((n) => n.id)).toEqual([4]);
  });
  it("lists priority notes on their own", () => {
    const all = [note(1, 0, { priority: true }), note(2, 0), note(3, 0, { priority: true, locked: true })];
    expect(inView(all, { t: "list", priority: true }).map((n) => n.id)).toEqual([1]);
  });
  it("says how long ago the last sync was", () => {
    expect([10_000, 5 * 60_000, DAY, 45 * DAY].map((ago) => syncAgo(now - ago, now).replace(/\s/g, " "))).toEqual(["just now", "5 min ago", "yesterday at 12:00 PM", "Nov 12 at 12:00 PM"]);
  });
  it("counts a partial day as a day left", () => {
    expect(daysLeft(now, now)).toBe(30);
    expect(daysLeft(now - 29.5 * DAY, now)).toBe(1);
  });
});

describe("cards and search", () => {
  it("previews the line that matched", () => {
    expect(searchPreview("Trip\nTent\n☐ Torch", "tor")).toEqual({ text: "Torch", matched: true });
    expect(searchPreview("Trip\nTent", "trip")).toEqual({ text: "Tent", matched: false });
    expect(searchPreview("Trip", "")).toBeNull();
  });
  it("marks every match, whatever its case", () => {
    expect(highlight("Tea and tea", "TEA").filter((r) => r.hit).map((r) => r.text)).toEqual(["Tea", "tea"]);
  });
  it("finds the title's colors past its leading spaces", () => {
    expect(titleColors({ body: " Hi", doc: '{"blocks":[{"text":" Hi","colors":[[1,2,3]]}]}' })).toEqual([3, 0]);
  });
});
