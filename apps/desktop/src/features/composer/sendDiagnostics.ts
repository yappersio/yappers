// The hidden "/send-diags" command (test 0.0.1 #68): typed alone in a DM or channel composer and
// sent, it asks once, then puts the diagnostics report and the recent log, as one redacted ZIP,
// into the composer's tray, ready to send. Nothing suggests it -- not the + menu, not the slash
// suggestions, not a hint: only people who know it use it.

import { commandErrorCode } from "../../bridge/commandErrors";
import { diagnosticsArchive } from "../../bridge/saveFilesBridge";
import type { Locale, MessageCatalog } from "../../i18n/types";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { diagnosticsReport, readDiagnostics } from "../settings/diagnosticsModel";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import type { AddOutcome, PastedSource } from "./composerFiles";

const COMMAND = "/send-diags";

/** Where the command may run: a private conversation, never a Space channel. */
export type DiagnosticsConversation = "dm" | "notes" | "space";

/**
 * Whether a draft is the command alone (blanks around it aside), in a place
 * the archive may go. A Space channel is refused: every member and every
 * later history reader would keep the ZIP, so the command runs only in a DM
 * (support included) or the user's own notes.
 */
export function isSendDiagnostics(
  draft: string,
  conversation: DiagnosticsConversation = "dm",
): boolean {
  return conversation !== "space" && draft.trim() === COMMAND;
}

/** The archive's file name: the minute it was made, so two never share one. */
export function diagnosticsFileName(now: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return `yappers-diagnostics-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-`
    + `${pad(now.getHours())}${pad(now.getMinutes())}.zip`;
}

/**
 * Asks, then makes the archive while the question stays open and hands it to the composer's own
 * `add` (its checks, its tray, its notices). `cancelled` when the reader said no or it could not be
 * made (the question said why); otherwise how adding the file went.
 */
export async function attachDiagnostics(
  confirm: Confirm,
  text: MessageCatalog["composer"]["sendDiagnostics"],
  errorMessage: (code: string) => string,
  locale: Locale,
  add: (sources: PastedSource[]) => Promise<AddOutcome>,
): Promise<AddOutcome | "cancelled"> {
  const answer = await confirm<Uint8Array>({
    title: text.title,
    description: text.description,
    confirmLabel: text.confirmLabel,
    action: async () => {
      try {
        const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
        const spaceIds = list?.kind === "spaceList" ? list.spaces.map((space) => space.spaceId) : [];
        const report = diagnosticsReport(await readDiagnostics(spaceIds));
        const { look } = appliedAppearanceStore.getState().effective;
        return { ok: true, value: await diagnosticsArchive({ look, locale }, report) };
      } catch (error) {
        return { ok: false, message: errorMessage(commandErrorCode(error)) };
      }
    },
  });
  if (answer.status !== "confirmed" || answer.value === undefined) return "cancelled";
  const content = new Blob([answer.value as BlobPart], { type: "application/zip" });
  return add([{
    name: diagnosticsFileName(new Date()),
    type: "application/zip",
    size: content.size,
    content,
  }]);
}
