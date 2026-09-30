// The Copy button of a code block, apart from React (test round 1, T21). A press writes the code
// to the clipboard; when that lands the block says "Copied" for a moment and the reader is told
// (`copied`), and when the clipboard is missing or refuses (no permission, an insecure page, a
// full system) the reader is told that instead (`failed`) and the button stays as it was. A press
// while "Copied" still shows starts the moment over. `attach` opens a session and returns its
// stop: after the stop the block shows nothing of a write that lands late (the reader is still
// told how it went), so a row that left the screen holds no timer.

import { createStore, type StoreApi } from "zustand/vanilla";

/** How long the button says "Copied". */
export const COPIED_MS = 1_500;

export interface CodeCopierDependencies {
  /** Writes `text` to the clipboard; throws or rejects when it cannot. */
  write(text: string): Promise<void>;
  /** The write landed. */
  copied(): void;
  /** The write did not land. */
  failed(): void;
  /** Runs `callback` after `ms`; returns the way to cancel it. */
  wait(callback: () => void, ms: number): () => void;
}

export interface CodeCopierState {
  /** The button says "Copied". */
  copied: boolean;
}

export interface CodeCopier {
  store: StoreApi<CodeCopierState>;
  copy(code: string): void;
  /** The block is on screen; returns the stop for when it leaves. */
  attach(): () => void;
}

export function createCodeCopier(dependencies: CodeCopierDependencies): CodeCopier {
  const store = createStore<CodeCopierState>()(() => ({ copied: false }));
  let sessions = 0;
  let live = false;
  let cancelReset: (() => void) | null = null;

  function clearReset(): void {
    cancelReset?.();
    cancelReset = null;
  }

  return {
    store,
    copy(code) {
      const mine = sessions;
      let written: Promise<void>;
      try {
        written = dependencies.write(code);
      } catch (error) {
        written = Promise.reject(error);
      }
      written.then(
        () => {
          dependencies.copied();
          if (!live || mine !== sessions) return;
          clearReset();
          store.setState({ copied: true });
          cancelReset = dependencies.wait(() => {
            cancelReset = null;
            store.setState({ copied: false });
          }, COPIED_MS);
        },
        () => dependencies.failed(),
      );
    },
    attach() {
      sessions += 1;
      const mine = sessions;
      live = true;
      return () => {
        if (mine !== sessions) return;
        live = false;
        clearReset();
        store.setState({ copied: false });
      };
    },
  };
}
