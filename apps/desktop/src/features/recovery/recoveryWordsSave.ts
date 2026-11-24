// Save for the recovery words (test round 1, J): the words go to the desktop, which checks that
// they are a recovery phrase, asks where to save through the native dialog, and writes a .txt with
// the warning above the numbered words (`saveRecoveryWords` in `saveFilesBridge.ts`). This only
// calls it and words the outcome; the words are never kept, logged or echoed in a message.

import { commandErrorCode } from "../../bridge/backend";
import { saveRecoveryWords, type SavedFile } from "../../bridge/saveFilesBridge";
import type { MessageCatalog } from "../../i18n/types";

export type SaveWordsResult =
  | { kind: "saved"; destination: string }
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

/** What a status line under the buttons says, and in which tone. */
export interface WordsStatus {
  tone: "success" | "error";
  text: string;
}

/** Saves `words` under `header` (the warning, in the reader's language); never throws. */
export async function runSaveWords(
  words: string,
  header: string,
  filterName: string,
  save: (words: string, header: string, filterName: string) => Promise<SavedFile | null> = saveRecoveryWords,
): Promise<SaveWordsResult> {
  try {
    const saved = await save(words, header, filterName);
    if (saved === null) return { kind: "cancelled" };
    return { kind: "saved", destination: saved.destination };
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  }
}

/** What to tell the user about a save: nothing after a cancel. */
export function saveWordsStatus(
  result: SaveWordsResult,
  text: MessageCatalog["recovery"],
): WordsStatus | null {
  switch (result.kind) {
    case "saved":
      return { tone: "success", text: text.wordsSaved(result.destination) };
    case "failed":
      return { tone: "error", text: text.wordsSaveFailed(result.code) };
    case "cancelled":
      return null;
  }
}
