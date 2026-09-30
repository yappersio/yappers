// Which grammar colours a fenced block: the word after its opening fence, by name ("rust") or by
// file extension ("rs"), over the languages the attachment viewer's code view knows
// (`shared/files/fileKind.ts`). A word that names none leaves the block plain.

import { detectFileKind, type CodeLanguage } from "../../../files/fileKind";

/** Full names that are not file extensions. */
const NAMES: Readonly<Record<string, CodeLanguage>> = {
  javascript: "javascript",
  node: "javascript",
  nodejs: "javascript",
  typescript: "typescript",
  python: "python",
  rust: "rust",
  golang: "go",
  shell: "bash",
  console: "bash",
  terminal: "bash",
};

/** The grammar for a fence's language word, or null. */
export function codeLanguageOf(word: string | null): CodeLanguage | null {
  if (word === null) return null;
  const name = word.toLowerCase();
  return NAMES[name] ?? detectFileKind(`code.${name}`, "").language;
}
