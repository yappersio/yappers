import { ArrowDown, ArrowUp, ImagePlus, Star, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { saveStickerPack } from "../../bridge/saveFilesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { LICENSES } from "../../shared/stickerPack/core.mjs";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import {
  exportMadePack,
  movedDraft,
  prepareSticker,
  saveMadePack,
  saveProblems,
  type PackDraftRefusal,
  type PackDraftSticker,
} from "./makePack";
import { stickerTitle } from "./personalStickerStore";
import { STICKER_ACCEPT } from "./stickerPicture";

/** Object URLs for the drafts' thumbnails, revoked when a draft leaves or the dialog closes. */
function useThumbnails(drafts: readonly PackDraftSticker[]): Map<string, string> {
  const urls = useRef(new Map<string, string>());
  const map = useMemo(() => {
    const next = new Map<string, string>();
    for (const draft of drafts) {
      const known = urls.current.get(draft.key);
      if (known !== undefined) next.set(draft.key, known);
      else {
        const copy = new Uint8Array(draft.bytes.byteLength);
        copy.set(draft.bytes);
        next.set(draft.key, URL.createObjectURL(new Blob([copy.buffer], { type: `image/${draft.extension}` })));
      }
    }
    for (const [key, url] of urls.current) if (!next.has(key)) URL.revokeObjectURL(url);
    urls.current = next;
    return next;
  }, [drafts]);
  useEffect(() => () => {
    for (const url of urls.current.values()) URL.revokeObjectURL(url);
    urls.current = new Map();
  }, []);
  return map;
}

/**
 * Make a sticker pack: add several pictures at once (still pictures are fitted into 320 px, animated
 * GIF and WebP go as they are), give each a title and emoji, choose the cover and the order, then
 * Save pack stores them through the host's sticker import and keeps them as one personal pack.
 * Export file writes the same zip as the website's sticker pack maker. `initial` is a test and
 * preview seam.
 */
export function MakePackDialog({
  open,
  onClose,
  portal,
  initial,
}: {
  open: boolean;
  onClose(): void;
  portal?: boolean;
  initial?: { name?: string; drafts?: PackDraftSticker[]; author?: string };
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions.maker;
  const [name, setName] = useState(initial?.name ?? "");
  const [author, setAuthor] = useState(initial?.author ?? "");
  const [license, setLicense] = useState<string>(LICENSES[0]);
  const [drafts, setDrafts] = useState<PackDraftSticker[]>(initial?.drafts ?? []);
  const [coverKey, setCoverKey] = useState(initial?.drafts?.[0]?.key ?? "");
  const [refusals, setRefusals] = useState<string[]>([]);
  const [picking, setPicking] = useState(false);
  const [saving, setSaving] = useState<{ done: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tried, setTried] = useState(false);
  const abort = useRef<AbortController | null>(null);
  const thumbnails = useThumbnails(drafts);
  const canExport = !isMobileRuntime();

  const cover = drafts.some((draft) => draft.key === coverKey) ? coverKey : (drafts[0]?.key ?? "");
  const problems = saveProblems(name, drafts);

  const reset = () => {
    setName("");
    setAuthor("");
    setDrafts([]);
    setCoverKey("");
    setRefusals([]);
    setError(null);
    setTried(false);
    setSaving(null);
  };
  const close = () => {
    abort.current?.abort();
    reset();
    onClose();
  };

  const pick = async (files: FileList) => {
    setPicking(true);
    setRefusals([]);
    const added: PackDraftSticker[] = [];
    const refused: string[] = [];
    try {
      for (const file of Array.from(files)) {
        const result = await prepareSticker(file, drafts.length + added.length);
        if ("refused" in result) refused.push(text.refused[result.refused as PackDraftRefusal](result.name));
        else added.push(result);
      }
    } finally {
      setPicking(false);
    }
    setDrafts((current) => [...current, ...added]);
    setRefusals([...new Set(refused)]);
  };

  const update = (key: string, patch: Partial<Pick<PackDraftSticker, "title" | "emoji">>) =>
    setDrafts((current) => current.map((draft) => (draft.key === key ? { ...draft, ...patch } : draft)));

  const save = () => {
    setTried(true);
    if (problems.length > 0) return;
    setError(null);
    setSaving({ done: 0 });
    const controller = new AbortController();
    abort.current = controller;
    saveMadePack(name, cover, drafts, (done) => setSaving({ done }), controller.signal)
      .then((result) => {
        if (result === "added") {
          toast.show({ tone: "positive", title: text.saved, owner: "expressions" });
          close();
        }
      })
      .catch((failure: unknown) => {
        setSaving(null);
        setError(commandErrorMessage(locale, commandErrorCode(failure)));
      });
  };

  const exportFile = () => {
    setTried(true);
    const result = exportMadePack(name, author, license, cover, drafts);
    if (result.zip === null) {
      setError(result.problems.some((problem) => problem.field === "author") ? text.needAuthor : text.problem);
      return;
    }
    setError(null);
    // The desktop asks where to save (its own save dialog), as the other file saves do.
    void saveStickerPack(result.zip, result.id)
      .then((saved) => {
        if (saved !== null) toast.show({ tone: "positive", title: text.fileSaved, owner: "expressions" });
      })
      .catch((failure: unknown) => setError(commandErrorMessage(locale, commandErrorCode(failure))));
  };

  const nameProblem = tried && problems.some((problem) => problem.field === "title");
  const stickerProblem = tried && problems.some((problem) => problem.field === "stickers");
  const busy = saving !== null;

  return (
    <HubDialog
      open={open}
      onClose={close}
      title={text.title}
      description={text.hint}
      closeLabel={messages.common.close}
      size="lg"
      portal={portal}
      dismissLocked={busy}
      feedback={
        busy ? (
          <HubProgress
            value={drafts.length === 0 ? 0 : saving.done / drafts.length}
            label={text.saving(saving.done, drafts.length)}
            valueText={text.saving(saving.done, drafts.length)}
          />
        ) : error !== null ? (
          <p role="alert" className="hub-sticker-import-error">{error}</p>
        ) : null
      }
      footer={
        <>
          <HubButton type="button" variant="secondary" onClick={close} disabled={busy}>
            {messages.expressions.importLink.cancel}
          </HubButton>
          <HubButton type="button" variant="primary" onClick={save} state={busy ? "busy" : "idle"}>
            {text.save}
          </HubButton>
        </>
      }
    >
      <div className="hub-sticker-maker">
        <HubTextField
          aria-label={text.name}
          placeholder={text.name}
          value={name}
          aria-invalid={nameProblem ? true : undefined}
          disabled={busy}
          onChange={(event) => setName(stickerTitle(event.target.value))}
        />
        {nameProblem && <p className="hub-sticker-import-error">{text.needName}</p>}
        <div className="hub-sticker-maker-pick">
          <HubFileTrigger
            label={text.pick}
            icon={<ImagePlus aria-hidden="true" size={16} />}
            accept={STICKER_ACCEPT}
            multiple
            busy={picking}
            disabled={busy}
            onFiles={(files) => void pick(files)}
          />
          <span data-type="caption" className="hub-sticker-maker-count" aria-live="polite">{text.count(drafts.length)}</span>
        </div>
        <p data-type="caption" className="hub-sticker-import-note">{text.formats}</p>
        {refusals.map((refusal) => (
          <p key={refusal} role="alert" className="hub-sticker-import-error">{refusal}</p>
        ))}
        {stickerProblem && <p className="hub-sticker-import-error">{text.needSticker}</p>}
        {drafts.length === 0 ? (
          <p className="hub-sticker-import-note">{text.empty}</p>
        ) : (
          <ol className="hub-sticker-maker-list">
            {drafts.map((draft, index) => (
              <li key={draft.key} className="hub-sticker-maker-row">
                <img className="hub-sticker-maker-thumb" src={thumbnails.get(draft.key)} alt="" width={64} height={64} />
                <div className="hub-sticker-maker-fields">
                  <HubTextField
                    size="sm"
                    aria-label={`${text.stickerTitle} ${index + 1}`}
                    placeholder={text.stickerTitle}
                    value={draft.title}
                    disabled={busy}
                    onChange={(event) => update(draft.key, { title: stickerTitle(event.target.value) })}
                  />
                  <HubTextField
                    size="sm"
                    aria-label={`${text.emoji} ${index + 1}`}
                    placeholder={text.emoji}
                    value={draft.emoji}
                    disabled={busy}
                    onChange={(event) => update(draft.key, { emoji: event.target.value })}
                  />
                  <span data-type="caption" className="hub-sticker-maker-kind">{draft.animated ? text.animated : text.still}</span>
                </div>
                <div className="hub-sticker-maker-actions">
                  <HubIconButton
                    size="sm"
                    label={text.cover}
                    pressed={draft.key === cover}
                    icon={<Star aria-hidden="true" size={16} />}
                    disabled={busy}
                    onClick={() => setCoverKey(draft.key)}
                  />
                  <HubIconButton
                    size="sm"
                    label={text.moveUp}
                    icon={<ArrowUp aria-hidden="true" size={16} />}
                    disabled={busy || index === 0}
                    onClick={() => setDrafts((current) => movedDraft(current, draft.key, -1))}
                  />
                  <HubIconButton
                    size="sm"
                    label={text.moveDown}
                    icon={<ArrowDown aria-hidden="true" size={16} />}
                    disabled={busy || index === drafts.length - 1}
                    onClick={() => setDrafts((current) => movedDraft(current, draft.key, 1))}
                  />
                  <HubIconButton
                    size="sm"
                    tone="danger"
                    label={text.remove}
                    icon={<Trash2 aria-hidden="true" size={16} />}
                    disabled={busy}
                    onClick={() => setDrafts((current) => current.filter((entry) => entry.key !== draft.key))}
                  />
                </div>
              </li>
            ))}
          </ol>
        )}
        {canExport && (
          <section className="hub-sticker-maker-export" aria-label={text.exportTitle}>
            <h3 data-type="caption" className="hub-expression-sticker-heading">{text.exportTitle}</h3>
            <p className="hub-sticker-import-note">{text.exportHint}</p>
            <div className="hub-sticker-maker-export-fields">
              <HubTextField
                aria-label={text.author}
                placeholder={text.author}
                value={author}
                disabled={busy}
                onChange={(event) => setAuthor(stickerTitle(event.target.value))}
              />
              <HubSelect
                label={text.license}
                labelVisibility="hidden"
                value={license}
                onValueChange={setLicense}
                options={LICENSES.map((value) => ({ value, label: value }))}
                placeholder={text.license}
                disabled={busy}
              />
              <HubButton type="button" variant="secondary" onClick={exportFile} disabled={busy}>
                {text.export}
              </HubButton>
            </div>
          </section>
        )}
      </div>
    </HubDialog>
  );
}
