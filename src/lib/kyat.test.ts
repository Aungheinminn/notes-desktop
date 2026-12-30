import { expect, it } from "vitest";
import { budgetTotals, formatKyat, groupedCaret, groupKyat, parseKyat } from "./kyat";

it("amounts are whole kyat with commas", () => {
  expect([30_000_000, 0, 1_550].map(formatKyat)).toEqual(["300,000", "0", "16"]);
  expect(["300,000", "", "၁၅၀၀"].map(parseKyat)).toEqual([30_000_000, 0, 150_000]);
});

it("an amount is grouped as it is typed", () => {
  expect(["1234", "0", "", "15.000x", "1234567890123", "၁၅၀၀"].map(groupKyat)).toEqual(["1,234", "", "", "15,000", "123,456,789,012", "1,500"]);
});

it("the caret stays before the same digits", () => {
  expect(groupedCaret("1234", 4, "1,234")).toBe(5);
  expect(groupedCaret("1234", 2, "1,234")).toBe(3);
  expect(groupedCaret("1,234", 0, "1,234")).toBe(0);
});

it("totals say what is left, or how far over", () => {
  expect(budgetTotals(30_000, [{ amount: 10_000 }, { amount: 5_000 }])).toEqual({ spent: 15_000, left: 15_000, over: false, share: 0.5 });
  expect(budgetTotals(100, [{ amount: 150 }])).toEqual({ spent: 150, left: -50, over: true, share: 1 });
  expect(budgetTotals(100, [{ amount: 100 }]).over).toBe(false);
});
