import { expect, it } from "vitest";
import en from "./en.json";
import my from "./my.json";

/** Names and formats that are the same in every language. */
const SAME = ["app_name", "format_short", "language_english", "language_burmese", "google_mark", "drive_section", "recovery_key_hint"];
const burmese: Partial<Record<string, string>> = my;
const placeholders = (text: string) => [...text.matchAll(/%(?:\d\$)?[sd]/g)].map((m) => m[0]).sort();

it("every text is in Burmese", () => {
  expect(Object.keys(en).filter((key) => !SAME.includes(key) && !burmese[key])).toEqual([]);
});

it("Burmese texts fill in the same values", () => {
  for (const [key, text] of Object.entries(my)) expect([key, placeholders(text)]).toEqual([key, placeholders((en as Record<string, string>)[key])]);
});

it("no Burmese text is about a phone", () => {
  expect(Object.entries(my).filter(([, text]) => /ဖုန်း|ဖိထား|ကြာကြာဖိ/.test(text))).toEqual([]);
});
