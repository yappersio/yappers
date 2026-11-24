// The hidden "/perf-diags" command (test 0.0.1, m6): typed alone in a DM or channel composer and
// sent, it asks once, then runs the motion tour (`perfDiagnostics/perfTour.ts`) and puts its
// report, as a text file, into the tray of the conversation it was typed in, ready to send. The
// tour leaves that conversation, so the composer that shows it again takes the file
// (`usePerfReportDelivery`); when none does, or it cannot take it, the report is saved through the
// desktop's save dialog. Like "/send-diags", nothing suggests it.

import { useEffect, useRef } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { saveLogs } from "../../bridge/saveFilesBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { perfTourAvailable, runPerfTour } from "../perfDiagnostics/perfTour";
import { textFileSource, type AddOutcome, type PastedSource } from "./composerFiles";

const COMMAND = "/perf-diags";
/** How long the conversation's composer has to come back and take the report. */
const DELIVERY_WAIT_MS = 4_000;
/** The composer takes the report once it has stayed mounted this long. */
const SETTLE_MS = 300;

type PerfText = MessageCatalog["composer"]["perfDiagnostics"];

interface PendingReport {
  /** The conversation the command was typed in (`directSendKey`, `scopedSendKey`). */
  conversationKey: string;
  report: string;
  file: PastedSource;
  text: PerfText;
  fileFilter: string;
}

const pendingStore = createStore<{ pending: PendingReport | null }>()(() => ({ pending: null }));

/** Whether a draft is the command alone (blanks around it aside). */
export function isPerfDiagnostics(draft: string): boolean {
  return draft.trim() === COMMAND;
}

/** The report's file name: the minute it was made. */
function reportFileName(now: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return `yappers-motion-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-`
    + `${pad(now.getHours())}${pad(now.getMinutes())}.txt`;
}

async function saveReport(pending: PendingReport): Promise<void> {
  try {
    const saved = await saveLogs(pending.report, pending.fileFilter);
    if (saved !== null) toast.show({ tone: "positive", title: pending.text.saved });
  } catch {
    toast.show({ tone: "danger", title: pending.text.failed });
  }
}

/** Takes the pending report off the queue if it is still `pending`. */
function take(pending: PendingReport): boolean {
  if (pendingStore.getState().pending !== pending) return false;
  pendingStore.setState({ pending: null });
  return true;
}

function deliver(conversationKey: string, report: string, text: PerfText, fileFilter: string): void {
  const pending: PendingReport = {
    conversationKey, report, text, fileFilter, file: textFileSource(report, reportFileName(new Date())),
  };
  pendingStore.setState({ pending });
  window.setTimeout(() => {
    if (take(pending)) void saveReport(pending);
  }, DELIVERY_WAIT_MS);
}

/**
 * Asks, then starts the tour from the conversation `conversationKey`. Once the reader agreed,
 * `clearCommand` empties the draft (before the tour leaves the conversation); the tour and the
 * report follow on their own.
 */
export async function startPerfDiagnostics(
  confirm: Confirm,
  text: PerfText,
  fileFilter: string,
  conversationKey: string,
  clearCommand: () => void,
): Promise<void> {
  if (!perfTourAvailable()) return;
  const answer = await confirm({ title: text.title, description: text.description, confirmLabel: text.confirmLabel });
  if (answer.status !== "confirmed" || !perfTourAvailable()) return;
  clearCommand();
  void runPerfTour(text).then(
    (result) => {
      if (result.kind === "done") deliver(conversationKey, result.report, text, fileFilter);
    },
    () => toast.show({ tone: "danger", title: text.failed }),
  );
}

/** The conversation's composer takes a finished report into its tray (`add` is its own adder). */
export function usePerfReportDelivery(
  conversationKey: string,
  add: (sources: PastedSource[]) => Promise<AddOutcome>,
): void {
  const pending = useStore(pendingStore, (state) => state.pending);
  const latestAdd = useRef(add);
  latestAdd.current = add;
  useEffect(() => {
    if (pending === null || pending.conversationKey !== conversationKey) return undefined;
    // A composer that goes again at once (a remount as the route settles) leaves it to the next.
    const timer = window.setTimeout(() => {
      if (!take(pending)) return;
      void latestAdd.current([pending.file]).then(
        (outcome) => {
          if (outcome.kind !== "added") void saveReport(pending);
        },
        () => void saveReport(pending),
      );
    }, SETTLE_MS);
    return () => window.clearTimeout(timer);
  }, [conversationKey, pending]);
}
