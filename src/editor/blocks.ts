import { closeHistory } from "@tiptap/pm/history";
import type { Editor } from "@tiptap/react";
import { t } from "../i18n";
import { toast } from "../ui/overlay";

/** Set just before a block is inserted from the toolbar, so its view opens ready to use. */
let fresh = false;
export const markFresh = () => { fresh = true; };
export const takeFresh = () => { const was = fresh; fresh = false; return was; };

/** Undo in the message puts the block back even if more was typed since. */
export function removeBlock(editor: Editor, pos: number | undefined, message: string) {
  const node = pos === undefined ? null : editor.state.doc.nodeAt(pos);
  if (pos === undefined || !node) return;
  editor.view.dispatch(closeHistory(editor.state.tr).delete(pos, pos + node.nodeSize));
  editor.commands.focus();
  toast(message, t("undo"), () => {
    if (editor.isDestroyed) return;
    const { doc } = editor.state;
    const at = pos <= doc.content.size && doc.resolve(pos).depth === 0 ? pos : doc.content.size;
    editor.view.dispatch(closeHistory(editor.state.tr).insert(at, node));
  });
}
