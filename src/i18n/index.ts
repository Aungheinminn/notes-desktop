import en from "./en.json";
import my from "./my.json";

export type Lang = "en" | "my";
type Plural = { [K in keyof typeof en]: K extends `${infer P}_other` ? P : never }[keyof typeof en];

let current: Lang = "en";
export const setLang = (lang: Lang) => { current = lang; };
export const lang = () => current;

function fill(text: string, args: (string | number)[]): string {
  let next = 0;
  return text.replace(/%(?:(\d)\$)?[sd]/g, (_, n?: string) => String(args[n ? Number(n) - 1 : next++] ?? ""));
}

/** Lines new to the desktop app have no Burmese yet, so they fall back to English. */
export function t(key: keyof typeof en, ...args: (string | number)[]): string {
  const text = current === "my" ? (my as Partial<Record<string, string>>)[key] ?? en[key] : en[key];
  return fill(text, args);
}

export const tn = (key: Plural, count: number): string =>
  t(`${key}_${count === 1 ? "one" : "other"}` as keyof typeof en, count);
