import { useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { addDroppedBrowserFiles, addDroppedFiles, type AddOutcome, type FileAdder } from "./composerFiles";

export function useDropImport(adder: FileAdder, conversation: string) {
  const { messages, localeTag } = useI18n();
  const job = useRef<AbortController | null>(null);
  const [progress, setProgress] = useState<{ name: string; fraction?: number; committing: boolean } | null>(null);
  useEffect(() => () => {
    job.current?.abort();
    job.current = null;
    setProgress(null);
  }, [conversation]);

  async function start(input: File[] | string[]): Promise<AddOutcome> {
    if (job.current) return { kind: "busy" };
    const controller = new AbortController();
    job.current = controller;
    const started = performance.now();
    try {
      if (typeof input[0] === "string") {
        setProgress({ name: input[0].split(/[\\/]/).pop() ?? "", committing: true });
        return await addDroppedFiles(input as string[], adder);
      }
      return await addDroppedBrowserFiles(input as File[], adder, undefined, {
        signal: controller.signal,
        update(name, fraction, committing = false) {
          if (job.current === controller) setProgress({ name, fraction, committing });
        },
      });
    } finally {
      console.info("Drop selection ms", performance.now() - started);
      if (job.current === controller) {
        job.current = null;
        setProgress(null);
      }
    }
  }

  const status = messages.composer.preparingFile;
  return {
    start,
    chip: progress && (
      <div className="hub-drop-preparation">
        <span data-type="caption">{status} <bdi>{progress.name}</bdi></span>
        {progress.fraction !== undefined && <span data-numeric="">{new Intl.NumberFormat(localeTag, {
          style: "percent",
        }).format(progress.fraction)}</span>}
        {!progress.committing && <HubButton type="button" size="sm" variant="ghost"
          onClick={() => job.current?.abort()}>{messages.common.cancel}</HubButton>}
        <HubProgress label={status} value={progress.fraction} />
      </div>
    ),
  };
}
