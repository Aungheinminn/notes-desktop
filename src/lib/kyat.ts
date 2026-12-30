/** Amounts are in hundredths of a kyat, as Kashy keeps them, but only ever shown and typed whole. Follows the Android app's Budget.kt. */

const MAX_DIGITS = 12;

const digitsOf = (typed: string) => typed.replace(/[၀-၉]/g, (c) => String(c.charCodeAt(0) - 0x1040)).replace(/[^0-9]/g, "");
const group = (kyat: number) => kyat.toLocaleString("en-US");

/** With commas and Latin digits in every language, as the budget line in a note needs. */
export const formatKyat = (amount: number) => group(Math.floor((amount + 50) / 100));

/** What an amount field shows for what was typed: only its digits, grouped. */
export function groupKyat(typed: string): string {
  const digits = digitsOf(typed).replace(/^0+/, "").slice(0, MAX_DIGITS);
  return digits && group(Number(digits));
}

/** 0 while there is no amount. */
export const parseKyat = (typed: string) => Number(digitsOf(typed).slice(0, MAX_DIGITS)) * 100;

/** Where the caret goes when `typed` is regrouped into `shown`: still before the same digits. */
export function groupedCaret(typed: string, caret: number, shown: string): number {
  let after = digitsOf(typed.slice(caret)).length;
  let at = shown.length;
  while (after > 0 && at > 0) if (/[0-9]/.test(shown[--at])) after--;
  return at;
}

export interface Totals { spent: number; left: number; over: boolean; /** From 0 to 1. */ share: number }

export function budgetTotals(budget: number, payments: { amount: number }[]): Totals {
  const spent = payments.reduce((sum, p) => sum + p.amount, 0);
  return { spent, left: budget - spent, over: spent > budget, share: budget > 0 ? Math.min(Math.max(spent / budget, 0), 1) : 0 };
}
