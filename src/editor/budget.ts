/** What a budget and its expenses write into a note's text. The same rules as the Android app's Budget.kt. */
import { closeHistory } from "@tiptap/pm/history";
import type { Node as PMNode } from "@tiptap/pm/model";
import type { EditorState, Transaction } from "@tiptap/pm/state";
import type { Payment } from "../api";
import { t } from "../i18n";
import en from "../i18n/en.json";
import my from "../i18n/my.json";
import { formatKyat } from "../lib/kyat";
import { EMBED_CHAR } from "../lib/richdoc";

interface Block { pos: number; node: PMNode }

/** A checklist item an expense is for. */
export interface Item { pos: number; name: string }

/** In every language, so a line written in one is found again in the other. */
const BUDGET_LINE = new RegExp(`^(?:${en.budget}|${my.budget}):\\s*[0-9,]+\\s*$`);

function blocksOf(doc: PMNode): Block[] {
  const out: Block[] = [];
  doc.forEach((node, pos) => { out.push({ pos, node }); });
  return out;
}

const isText = (node: PMNode) => node.type.name === "line";
const hasContent = ({ node }: Block) => !isText(node) || node.textContent.trim() !== "";
const after = ({ pos, node }: Block) => pos + node.nodeSize;

/** What a checklist item is called when matching it to payments; null for any other line. */
const itemName = (node: PMNode): string | null => (isText(node) && node.attrs.check !== null ? node.textContent.trim() : null);
const itemNamed = (blocks: Block[], name: string) => (name ? blocks.find(({ node }) => itemName(node) === name) : undefined);

function budgetLine(blocks: Block[]): Block | undefined {
  const title = blocks.findIndex(hasContent);
  return title < 0 ? undefined : blocks.slice(title + 1).find(({ node }) => isText(node) && node.attrs.check === null && BUDGET_LINE.test(node.textContent));
}

/** Other text for a line, in the look the old text started with. */
function setText(tr: Transaction, { pos, node }: Block, text: string): Transaction {
  return tr.replaceWith(pos + 1, pos + 1 + node.content.size, node.type.schema.text(text, node.firstChild?.marks));
}

/**
 * Writes the budget over the line already saying one, or else as a new line under the title. A note with nothing in it
 * also gets an empty checklist item to start from. The text is only ever written; nothing reads the budget back from it.
 */
export function writeBudgetLine(state: EditorState, budget: number): Transaction {
  const text = `${t("budget")}: ${formatKyat(budget)}`;
  const blocks = blocksOf(state.doc);
  const tr = closeHistory(state.tr);
  const old = budgetLine(blocks);
  if (old) return setText(tr, old, text);
  const { line } = state.schema.nodes;
  const title = blocks.find(hasContent);
  const added = [line.create(null, state.schema.text(text))];
  if (!title) added.push(line.create({ check: false }));
  return tr.insert(after(title ?? blocks[0]), added);
}

/** What shows at the right of a checklist item: what was paid for it, or an Add button when `paid` is empty. */
export interface ItemPay extends Item { paid: Payment[] }

export function itemPays(doc: PMNode, payments: Payment[]): ItemPay[] {
  return blocksOf(doc).flatMap(({ pos, node }) => {
    const name = itemName(node);
    if (!name) return [];
    const paid = payments.filter((p) => p.name === name);
    return !paid.length && node.attrs.check === true ? [] : [{ pos, name, paid }];
  });
}

/** The checklist item the caret is on, unless it is empty or already has a payment. */
export function itemAtCaret(state: EditorState, payments: Payment[]): Item | null {
  const { $head } = state.selection;
  if ($head.depth === 0) return null;
  const name = itemName($head.node(1));
  return name && !payments.some((p) => p.name === name) ? { pos: $head.before(1), name } : null;
}

/** A payment's name as a line of a note can hold it. */
export const cleanPaymentName = (typed: string) => typed.replace(/[\n\r\0]/g, " ").replaceAll(EMBED_CHAR, "").trim();

/**
 * Ticks what a new expense was for: the item it was added from, which also takes the name; else an item already called
 * that; else an empty unticked item. With none of those it is added as a new ticked item, after the last one, or after
 * the budget line, or at the end of the text.
 */
export function tickPaidItem(state: EditorState, name: string, from: Item | null): Transaction {
  const blocks = blocksOf(state.doc);
  const tr = closeHistory(state.tr);
  const source = from && (blocks.find(({ pos, node }) => pos === from.pos && itemName(node) === from.name) ?? itemNamed(blocks, from.name));
  const item = source ?? itemNamed(blocks, name) ?? blocks.find(({ node }) => itemName(node) === "" && node.attrs.check === false);
  if (item) {
    if (itemName(item.node) !== name) setText(tr, item, name);
    return tr.setNodeMarkup(item.pos, null, { ...item.node.attrs, check: true });
  }
  const last = blocks.findLast(({ node }) => itemName(node) !== null) ?? budgetLine(blocks) ?? blocks.findLast(hasContent) ?? blocks[0];
  return tr.insert(after(last), state.schema.nodes.line.create({ check: true }, state.schema.text(name)));
}

/**
 * Follows a payment renamed from `was` to `name`. While one of the note's `others` still goes by the old name the item
 * stays its, and the new name is treated as a new expense's. Null when the text stays as it is.
 */
export function renamePaidItem(state: EditorState, was: string, name: string, others: Payment[]): Transaction | null {
  if (was === name) return null;
  if (others.some((p) => p.name === was)) return tickPaidItem(state, name, null);
  const blocks = blocksOf(state.doc);
  const item = itemNamed(blocks, was);
  return item && !itemNamed(blocks, name) ? setText(closeHistory(state.tr), item, name) : null;
}
