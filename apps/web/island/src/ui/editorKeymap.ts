/**
 * CodeMirror's default keymap, less the one key the window owns.
 *
 * `defaultKeymap` binds `Mod-Enter` to `insertBlankLine`, which would run before the window's
 * Send shortcut and leave a stray line in the body. Dropped so the key only sends. It lives here,
 * reaching nothing, so the claim can be asserted without a window.
 */
import { defaultKeymap, redo } from "@codemirror/commands";
import type { KeyBinding } from "@codemirror/view";

export const SEND_KEY = "Mod-Enter";

export const EDITOR_KEYMAP = defaultKeymap.filter((binding) => binding.key !== SEND_KEY);

/** On Windows `historyKeymap` has Ctrl+Y alone, and the menu names Ctrl+Shift+Z for Redo. */
export const WINDOWS_REDO: KeyBinding = { win: "Mod-Shift-z", run: redo, preventDefault: true };
