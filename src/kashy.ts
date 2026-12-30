import { create } from "zustand";
import { api, type Spending } from "./api";

/** What Kashy has for a note: missing when it isn't installed or is too old, failed when it couldn't be read. */
export type KashyState = { t: "missing" } | { t: "failed" } | ({ t: "ready" } & Spending);

/** As last read for the note `noteId`. */
export const useKashy = create<{ noteId: number | null; state: KashyState | null }>(() => ({ noteId: null, state: null }));

/** `noteId` is 0 for a note that isn't saved yet. */
async function ask(noteId: number): Promise<KashyState> {
  try {
    const { kashy } = await api.kashySpending(noteId || null);
    return kashy ? { t: "ready", ...kashy } : { t: "missing" };
  } catch (e) {
    console.error(e);
    return { t: "failed" };
  }
}

let turn = 0;

export async function readKashy(noteId: number): Promise<KashyState> {
  const mine = ++turn;
  const state = await ask(noteId);
  if (mine === turn) useKashy.setState({ noteId, state });
  return state;
}

export async function paymentCount(noteId: number): Promise<number> {
  const state = await ask(noteId);
  return state.t === "ready" ? state.payments.length : 0;
}

let naming: Promise<void> = Promise.resolve();

/**
 * Brings the note's name on its payments up to date. One at a time, so locking a note always comes after the title it
 * had. A failure is only logged: the next change tries again, and locked notes are checked each time the app starts.
 */
export function nameInKashy(noteId: number) {
  naming = naming.then(() => api.kashyNameNote(noteId)).catch(console.error);
}
export const namesSettled = () => naming;
