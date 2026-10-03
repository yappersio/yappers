import { ImagePlus, RotateCcw, Undo2, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubSelect } from "../../../shared/ui/overlay/HubSelect";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../../shared/ui/primitive/HubFileTrigger";
import { HubSlider } from "../../../shared/ui/primitive/HubSlider";
import {
  createDefaultAppearance,
  sameAppearanceLayer,
  sameMessagesAppearanceTarget,
  type AppearanceConfig,
  type AppearanceOverrides,
  type MessagesAppearanceTarget,
} from "../../../state/layout/appearanceSchema";
import {
  UI_LAYOUT_MAX_BLUR,
  UI_LAYOUT_MAX_RADIUS,
} from "../../../state/layout/limits";
import type { UiLayoutDocument } from "../../../state/layout/schema";
import {
  uiLayoutStore,
  useUiLayoutStore,
  type UiLayoutRetryToken,
} from "../../../state/layout/uiLayoutStore";
import {
  beginAppearancePreview,
  endAppearancePreview,
  previewAppearanceLive,
  settleAppearancePreview,
} from "./appearancePresentation";
import { applyReadabilityGuard } from "./appearanceResolver";
import {
  appearanceOverridesBetween,
  readAppearanceLayer,
  resolveAppearanceTarget,
} from "./appearanceTarget";
import {
  createManagedImageBackground,
  type ManagedBackgroundImportError,
} from "./managedBackgroundAssets";
import { settleManagedBackgroundImport } from "./managedBackgroundImportHandoff";
import { managedBackgroundLifecycle } from "./managedBackgroundLifecycle";

// ---------------------------------------------------------------------------
// Sessions. The Messages route opens the inspector in its context column
// (design-system 9.6) and gives each opening a session id; the inspector
// registers it while mounted, and every asynchronous step checks it still
// owns that session for that target before it touches the layout.

let nextSessionId = -1;

/**
 * A new inspector session id. Negative, so it can never collide with the
 * Utility Layer's positive ids in the managed-background lifecycle, which
 * keys protections by session.
 */
export function allocateAppearanceSessionId(): number {
  const id = nextSessionId;
  nextSessionId -= 1;
  return id;
}

const openSessions = new Map<number, MessagesAppearanceTarget>();

function ownsAppearanceSession(
  sessionId: number,
  target: MessagesAppearanceTarget,
): boolean {
  const open = openSessions.get(sessionId);
  return open !== undefined && sameMessagesAppearanceTarget(open, target);
}

interface UndoEntry {
  target: MessagesAppearanceTarget;
  appearance: AppearanceConfig | AppearanceOverrides;
}

interface AppearanceCommitIntent {
  target: MessagesAppearanceTarget;
  expectedLayer: AppearanceConfig | AppearanceOverrides;
  undoAfterCommit: UndoEntry | null;
  importReadyAfterCommit: boolean;
}

type PendingAppearanceIntent = AppearanceCommitIntent & {
  retryToken: UiLayoutRetryToken;
};

type ImportState =
  | { status: "idle" | "importing" | "ready" }
  | { status: "error"; error: ManagedBackgroundImportError };

/**
 * The appearance inspector (design-system 10.9), the context column's
 * content while it is open: Selects, Sliders with formatted values and the
 * background import. Sliders preview live through CSS variables, batched to
 * one frame, and commit on release (P-08); selects commit at once; each
 * commit ends the preview, so the view shows what is stored. The Surface
 * opacity and Dim sliders start at the readability floor (nothing below it
 * would show). Blur commits wait for a short pause, so a run of key presses
 * bakes once. Undo restores the layer before the last commit; a panel can
 * reset to its Canvas or push its look to the whole Canvas.
 */
export function MessagesAppearanceInspector({
  document,
  sessionId,
  target,
  onClose,
}: {
  document: UiLayoutDocument;
  sessionId: number;
  target: MessagesAppearanceTarget;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const commitAppearance = useUiLayoutStore((state) => state.commitAppearance);
  const resolved =
    resolveAppearanceTarget(document, target) ?? createDefaultAppearance();
  const [draft, setDraft] = useState<AppearanceConfig>(resolved);
  const draftRef = useRef(draft);
  const [undoEntry, setUndoEntry] = useState<UndoEntry | null>(null);
  const undoRef = useRef<UndoEntry | null>(null);
  const pendingIntent = useRef<PendingAppearanceIntent | null>(null);
  const [importState, setImportState] = useState<ImportState>({
    status: "idle",
  });
  const [imageImportOpening, setImageImportOpening] = useState(true);
  const importGeneration = useRef(0);
  const blurCommit = useRef<number | null>(null);
  const targetKey = appearanceTargetKey(target);
  const imageAssetId =
    draft.background.kind === "managed-image" ? draft.background.assetId : null;
  const formats = useMemo(() => {
    const percent = new Intl.NumberFormat(localeTag, {
      style: "percent",
      maximumFractionDigits: 0,
    });
    const whole = new Intl.NumberFormat(localeTag, { maximumFractionDigits: 0 });
    return {
      percent: (value: number) => percent.format(value),
      pixels: (value: number) => text.pixels(whole.format(value)),
    };
  }, [localeTag, text]);

  useEffect(() => {
    let active = true;
    openSessions.set(sessionId, target);
    const next =
      resolveAppearanceTarget(document, target) ?? createDefaultAppearance();
    draftRef.current = next;
    setDraft(next);
    undoRef.current = null;
    setUndoEntry(null);
    pendingIntent.current = null;
    setImportState({ status: "idle" });
    setImageImportOpening(true);
    importGeneration.current += 1;
    beginAppearancePreview(target);
    void managedBackgroundLifecycle
      .openSession(
        { accountId: target.accountId, sessionId },
        { draft: next, undo: null, pending: null },
      )
      .then((result) => {
        if (!active || !ownsAppearanceSession(sessionId, target)) return;
        setImageImportOpening(false);
        if (result.status === "unavailable") {
          setImportState({ status: "error", error: "storage-failed" });
        }
      });
    return () => {
      active = false;
      // A Blur value still waiting for its pause is committed before the session ends.
      if (blurCommit.current !== null) {
        window.clearTimeout(blurCommit.current);
        blurCommit.current = null;
        void commit(draftRef.current);
      }
      openSessions.delete(sessionId);
      endAppearancePreview(target);
      void managedBackgroundLifecycle.closeSession({
        accountId: target.accountId,
        sessionId,
      });
    };
    // The session is the (session, target) pair; `document` is read once per session.
  }, [sessionId, targetKey]);

  useEffect(() => {
    if (readAppearanceLayer(document, target) === null) onClose();
  }, [document, onClose, target, targetKey]);

  // A background image that arrives while the inspector is open (an import):
  // the Blur levels bake as soon as the surface shows it.
  useEffect(() => {
    if (imageAssetId !== null) beginAppearancePreview(target);
  }, [imageAssetId, targetKey]);

  useEffect(() => {
    const pending = pendingIntent.current;
    if (
      pending === null ||
      !ownsAppearanceSession(sessionId, target) ||
      !sameAppearanceLayer(
        readAppearanceLayer(document, pending.target),
        pending.expectedLayer,
      )
    ) {
      return;
    }
    finishCommittedIntent(pending, document);
  }, [document, sessionId, targetKey]);

  function publishSessionProtection(
    nextDraft: AppearanceConfig,
    nextUndo = undoRef.current,
    nextPending = pendingIntent.current,
  ): boolean {
    return managedBackgroundLifecycle.updateSessionProtection(
      { accountId: target.accountId, sessionId },
      {
        draft: nextDraft,
        undo: nextUndo?.appearance ?? null,
        pending: nextPending?.undoAfterCommit?.appearance ?? null,
      },
    );
  }

  /** Takes `next` as the draft and shows it on the view (no render of the view). */
  function preview(next: AppearanceConfig): boolean {
    if (!publishSessionProtection(next)) return false;
    draftRef.current = next;
    setDraft(next);
    previewAppearanceLive(target, next);
    return true;
  }

  async function commit(
    next: AppearanceConfig,
    importReadyAfterCommit = false,
  ): Promise<boolean> {
    if (!ownsAppearanceSession(sessionId, target)) return false;
    const current = readAppearanceLayer(document, target);
    if (current === null) return false;
    const committed = await persistIntent({
      target,
      expectedLayer: persistedAppearance(document, target, next),
      undoAfterCommit: { target, appearance: structuredClone(current) },
      importReadyAfterCommit,
    });
    // A refused or failed write: the view shows the committed look again.
    if (!committed && ownsAppearanceSession(sessionId, target)) {
      settleAppearancePreview(target);
    }
    return committed;
  }

  async function resetPanel() {
    if (!ownsAppearanceSession(sessionId, target)) return;
    if (target.scope !== "panel") return;
    const current = readAppearanceLayer(document, target);
    const canvas = document.messages.canvases[target.canvasId];
    if (current === null || canvas === undefined) return;
    if (!preview(canvas.appearance)) return;
    await persistIntent({
      target,
      expectedLayer: {},
      undoAfterCommit: { target, appearance: structuredClone(current) },
      importReadyAfterCommit: false,
    });
  }

  async function applyToCanvas() {
    if (!ownsAppearanceSession(sessionId, target)) return;
    if (target.scope !== "panel") return;
    const canvas = document.messages.canvases[target.canvasId];
    if (canvas === undefined) return;
    const canvasTarget: MessagesAppearanceTarget = {
      scope: "canvas",
      accountId: target.accountId,
      canvasId: target.canvasId,
    };
    await persistIntent({
      target: canvasTarget,
      expectedLayer: structuredClone(draftRef.current),
      undoAfterCommit: {
        target: canvasTarget,
        appearance: structuredClone(canvas.appearance),
      },
      importReadyAfterCommit: false,
    });
  }

  async function undoLast() {
    const entry = undoEntry;
    if (entry === null) return;
    await persistIntent({
      target: entry.target,
      expectedLayer: structuredClone(entry.appearance),
      undoAfterCommit: null,
      importReadyAfterCommit: false,
    });
  }

  async function importBackground(file: File) {
    const requestGeneration = ++importGeneration.current;
    setImportState({ status: "importing" });
    const result = await managedBackgroundLifecycle.importForSession(
      { accountId: target.accountId, sessionId },
      file,
    );
    if (
      requestGeneration !== importGeneration.current ||
      !ownsAppearanceSession(sessionId, target)
    ) {
      if (result.status === "imported" || result.status === "duplicate") {
        await result.lease.release();
      }
      return;
    }
    if (result.status === "abandoned") return;
    if (result.status === "rejected") {
      setImportState({ status: "error", error: result.error });
      return;
    }
    // A new picture starts at the readability floor, as the view shows it.
    const next = applyReadabilityGuard({
      ...draftRef.current,
      background: createManagedImageBackground(result.asset.assetId),
    });
    if (!preview(next)) {
      await result.lease.release();
      if (
        requestGeneration === importGeneration.current &&
        ownsAppearanceSession(sessionId, target)
      ) {
        setImportState({ status: "error", error: "storage-failed" });
      }
      return;
    }
    await settleManagedBackgroundImport({
      requestGeneration,
      currentGeneration: () => importGeneration.current,
      ownsSession: () => ownsAppearanceSession(sessionId, target),
      commit: () => commit(next, true),
      release: () => result.lease.release(),
      onUncommitted: () => setImportState({ status: "idle" }),
    });
  }

  async function persistIntent(
    intent: AppearanceCommitIntent,
  ): Promise<boolean> {
    const operation = managedBackgroundLifecycle.acquireOperationFromSession(
      { accountId: target.accountId, sessionId },
      [
        intent.expectedLayer,
        ...(intent.undoAfterCommit === null
          ? []
          : [intent.undoAfterCommit.appearance]),
      ],
    );
    if (operation.status === "rejected") return false;
    try {
      const result = await commitAppearance(
        intent.target,
        intent.expectedLayer,
      );
      if (!ownsAppearanceSession(sessionId, target)) return false;
      if (result.status === "failed") {
        if (result.retryToken !== undefined) {
          pendingIntent.current ??= {
            ...intent,
            retryToken: result.retryToken,
          };
          publishSessionProtection(draftRef.current);
        }
        return false;
      }
      if (result.status !== "committed") return false;
      const committed = uiLayoutStore.getState().document;
      if (
        committed === null ||
        !sameAppearanceLayer(
          readAppearanceLayer(committed, intent.target),
          intent.expectedLayer,
        )
      ) {
        return false;
      }
      finishCommittedIntent(intent, committed);
      settleAppearancePreview(intent.target);
      if (!sameMessagesAppearanceTarget(intent.target, target)) settleAppearancePreview(target);
      return true;
    } finally {
      if (operation.status === "leased") {
        await operation.lease.release();
      }
    }
  }

  function finishCommittedIntent(
    intent: AppearanceCommitIntent,
    committed: UiLayoutDocument,
  ) {
    if (!ownsAppearanceSession(sessionId, target)) return;
    if (pendingIntent.current !== null && pendingIntent.current !== intent) {
      return;
    }
    const next = resolveAppearanceTarget(committed, target) ?? draftRef.current;
    if (!publishSessionProtection(next, intent.undoAfterCommit, null)) return;
    pendingIntent.current = null;
    undoRef.current = intent.undoAfterCommit;
    setUndoEntry(intent.undoAfterCommit);
    draftRef.current = next;
    setDraft(next);
    if (intent.importReadyAfterCommit) {
      setImportState({ status: "ready" });
    }
  }

  /** A discrete choice: commits at once (the view renders it). */
  function choose<Key extends keyof AppearanceConfig>(
    key: Key,
    value: AppearanceConfig[Key],
  ) {
    const next = { ...draftRef.current, [key]: value };
    if (!publishSessionProtection(next)) return;
    draftRef.current = next;
    setDraft(next);
    void commit(next);
  }

  function chooseBackground(
    background: AppearanceConfig["background"],
  ) {
    choose("background", background);
  }

  function slide<Key extends SliderKey>(key: Key, value: number) {
    preview({ ...draftRef.current, [key]: value });
  }

  function slideBackground(key: BackgroundSliderKey, value: number) {
    const background = draftRef.current.background;
    if (background.kind !== "managed-image") return;
    preview({ ...draftRef.current, background: { ...background, [key]: value } });
  }

  const release = () => void commit(draftRef.current);
  const releaseBlur = () => {
    if (blurCommit.current !== null) window.clearTimeout(blurCommit.current);
    blurCommit.current = window.setTimeout(() => {
      blurCommit.current = null;
      release();
    }, BLUR_COMMIT_PAUSE_MS);
  };
  const image = draft.background.kind === "managed-image" ? draft.background : null;
  // The lowest values the view can show (the readability guard lifts anything below them).
  const floors = applyReadabilityGuard({
    ...draft,
    surfaceOpacity: 0,
    background: image === null ? draft.background : { ...image, dim: 0 },
  });
  const minimumOpacity = floors.surfaceOpacity;
  const minimumDim = floors.background.kind === "managed-image" ? floors.background.dim : 0;

  return (
    <section
      data-scope="messages-appearance"
      data-part="root"
      data-appearance-target={target.scope}
      aria-labelledby="messages-appearance-title"
      className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-root"
    >
      <header data-scope="messages-appearance" data-part="header"
        className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-header"
      >
        <span data-scope="messages-appearance" data-part="heading"
          className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-heading"
        >
          <h3
            id="messages-appearance-title"
            data-scope="messages-appearance"
            data-part="title"
            data-type="panel-title"
            className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-title"
          >
            {text.appearanceTitle}
          </h3>
          <span data-scope="messages-appearance" data-part="target" data-type="caption"
            className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-target"
          >
            {appearanceTargetLabel(document, target, text)}
          </span>
        </span>
        <HubIconButton
          label={text.appearanceClose}
          size="sm"
          icon={<X aria-hidden="true" />}
          onClick={onClose}
        />
      </header>

      <div data-scope="messages-appearance" data-part="body"
        className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-body"
      >
        <Group label={text.appearanceGroupSurface}>
          <HubSelect
            label={text.appearanceMaterial}
            size="sm"
            value={draft.material}
            placeholder={text.appearanceMaterial}
            options={[
              { value: "solid", label: text.appearanceSolid },
              { value: "soft-glass", label: text.appearanceSoftGlass },
            ]}
            onValueChange={(value) =>
              choose("material", value as AppearanceConfig["material"])
            }
          />
          <HubSlider
            label={text.appearanceSurfaceOpacity}
            value={draft.surfaceOpacity}
            min={minimumOpacity}
            max={1}
            step={0.05}
            format={formats.percent}
            onValueChange={(value) => slide("surfaceOpacity", value)}
            onValueCommit={release}
          />
          <HubSlider
            label={text.appearanceFrameStrength}
            value={draft.frameStrength}
            min={0}
            max={1}
            step={0.05}
            format={formats.percent}
            onValueChange={(value) => slide("frameStrength", value)}
            onValueCommit={release}
          />
          <HubSelect
            label={text.appearanceFrameTint}
            size="sm"
            value={draft.frameTint}
            placeholder={text.appearanceFrameTint}
            options={[
              { value: "neutral", label: text.appearanceFrameNeutral },
              { value: "accent", label: text.appearanceFrameAccent },
            ]}
            onValueChange={(value) =>
              choose("frameTint", value as AppearanceConfig["frameTint"])
            }
          />
          <HubSlider
            label={text.appearancePanelRadius}
            value={draft.panelRadius}
            min={0}
            max={UI_LAYOUT_MAX_RADIUS}
            step={1}
            format={formats.pixels}
            onValueChange={(value) => slide("panelRadius", value)}
            onValueCommit={release}
          />
        </Group>

        <Group label={text.appearanceGroupMessages}>
          <HubSelect
            label={text.appearanceIncomingBubble}
            size="sm"
            value={draft.incomingBubbleSurface}
            placeholder={text.appearanceIncomingBubble}
            options={bubbleOptions(text)}
            onValueChange={(value) =>
              choose(
                "incomingBubbleSurface",
                value as AppearanceConfig["incomingBubbleSurface"],
              )
            }
          />
          <HubSelect
            label={text.appearanceOutgoingBubble}
            size="sm"
            value={draft.outgoingBubbleSurface}
            placeholder={text.appearanceOutgoingBubble}
            options={bubbleOptions(text)}
            onValueChange={(value) =>
              choose(
                "outgoingBubbleSurface",
                value as AppearanceConfig["outgoingBubbleSurface"],
              )
            }
          />
          <HubSlider
            label={text.appearanceBubbleRadius}
            value={draft.bubbleRadius}
            min={0}
            max={UI_LAYOUT_MAX_RADIUS}
            step={1}
            format={formats.pixels}
            onValueChange={(value) => slide("bubbleRadius", value)}
            onValueCommit={release}
          />
        </Group>

        <Group label={text.appearanceGroupBackground}>
          <HubSelect
            label={text.appearanceBackground}
            size="sm"
            value={backgroundChoice(draft)}
            placeholder={text.appearanceBackground}
            options={[
              { value: "none", label: text.appearanceBackgroundNone },
              { value: "canvas", label: text.appearanceBackgroundCanvas },
              { value: "muted", label: text.appearanceBackgroundMuted },
              { value: "accent", label: text.appearanceBackgroundAccent },
              ...(image !== null
                ? [{ value: "managed-image", label: text.appearanceManagedImage }]
                : []),
            ]}
            onValueChange={(value) =>
              chooseBackground(
                value === "none"
                  ? { kind: "none" }
                  : value === "managed-image"
                    ? draftRef.current.background
                    : {
                        kind: "safe-color",
                        token: value as "canvas" | "muted" | "accent",
                      },
              )
            }
          />
          <div data-scope="messages-appearance" data-part="import"
            className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-import"
          >
            <HubFileTrigger
              label={
                importState.status === "importing"
                  ? text.appearanceImportingBackground
                  : text.appearanceImportBackground
              }
              icon={<ImagePlus aria-hidden="true" />}
              variant="secondary"
              size="sm"
              accept="image/jpeg,image/png,image/webp"
              busy={importState.status === "importing"}
              disabled={imageImportOpening || importState.status === "importing"}
              onFiles={(files) => {
                const file = files[0];
                if (file !== undefined) void importBackground(file);
              }}
            />
            <p
              data-scope="messages-appearance"
              data-part="import-note"
              data-type="caption"
              data-tone={importState.status === "error" ? "danger" : undefined}
              role={importState.status === "error" ? "alert" : undefined}
              className={
                "hub-has-scope " +
                "hub-scope-messages-appearance " +
                "hub-has-part " +
                "hub-part-import-note"
              }
            >
              {importState.status === "error"
                ? text.appearanceImportError(importState.error)
                : text.appearanceChooseBackground}
            </p>
          </div>
          {image !== null && (
            <>
              <HubSelect
                label={text.appearanceImageFit}
                size="sm"
                value={image.fit}
                placeholder={text.appearanceImageFit}
                options={[
                  { value: "cover", label: text.appearanceImageCover },
                  { value: "contain", label: text.appearanceImageContain },
                ]}
                onValueChange={(value) =>
                  chooseBackground({ ...image, fit: value as "cover" | "contain" })
                }
              />
              <HubSlider
                label={text.appearanceImagePositionX}
                value={image.positionX}
                min={0}
                max={1}
                step={0.05}
                format={formats.percent}
                onValueChange={(value) => slideBackground("positionX", value)}
                onValueCommit={release}
              />
              <HubSlider
                label={text.appearanceImagePositionY}
                value={image.positionY}
                min={0}
                max={1}
                step={0.05}
                format={formats.percent}
                onValueChange={(value) => slideBackground("positionY", value)}
                onValueCommit={release}
              />
              <HubSlider
                label={text.appearanceImageDim}
                value={image.dim}
                min={minimumDim}
                max={1}
                step={0.05}
                format={formats.percent}
                onValueChange={(value) => slideBackground("dim", value)}
                onValueCommit={release}
              />
              <HubSlider
                label={text.appearanceImageBlur}
                value={image.blur}
                min={0}
                max={UI_LAYOUT_MAX_BLUR}
                step={1}
                format={formats.pixels}
                onValueChange={(value) => slideBackground("blur", value)}
                onValueCommit={releaseBlur}
              />
              <HubSelect
                label={text.appearanceImageTint}
                size="sm"
                value={image.tint}
                placeholder={text.appearanceImageTint}
                options={[
                  { value: "none", label: text.appearanceImageTintNone },
                  { value: "dark", label: text.appearanceImageTintDark },
                  { value: "light", label: text.appearanceImageTintLight },
                ]}
                onValueChange={(value) =>
                  chooseBackground({
                    ...image,
                    tint: value as "none" | "dark" | "light",
                  })
                }
              />
            </>
          )}
        </Group>
      </div>

      <footer data-scope="messages-appearance" data-part="footer"
        className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-footer"
      >
        <HubButton
          type="button"
          size="sm"
          variant="secondary"
          icon={<Undo2 aria-hidden="true" />}
          disabled={undoEntry === null}
          onClick={() => void undoLast()}
        >
          {text.appearanceUndo}
        </HubButton>
        {target.scope === "panel" && (
          <>
            <HubButton
              type="button"
              size="sm"
              variant="quiet"
              icon={<RotateCcw aria-hidden="true" />}
              onClick={() => void resetPanel()}
            >
              {text.appearanceResetPanel}
            </HubButton>
            <HubButton
              type="button"
              size="sm"
              variant="quiet"
              onClick={() => void applyToCanvas()}
            >
              {text.appearanceApplyCanvas}
            </HubButton>
          </>
        )}
      </footer>
    </section>
  );
}

type SliderKey = "surfaceOpacity" | "frameStrength" | "panelRadius" | "bubbleRadius";

/** How long Blur waits after its last change before it commits (and bakes). */
const BLUR_COMMIT_PAUSE_MS = 300;
type BackgroundSliderKey = "positionX" | "positionY" | "dim" | "blur";

function Group({ label, children }: { label: string; children: ReactNode }) {
  return (
    <section data-scope="messages-appearance" data-part="group" aria-label={label}
      className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-group"
    >
      <h4 data-scope="messages-appearance" data-part="group-label" data-type="section-label"
        className="hub-has-scope hub-scope-messages-appearance hub-has-part hub-part-group-label"
      >
        {label}
      </h4>
      {children}
    </section>
  );
}

function persistedAppearance(
  document: UiLayoutDocument,
  target: MessagesAppearanceTarget,
  effective: AppearanceConfig,
): AppearanceConfig | AppearanceOverrides {
  if (target.scope !== "panel") return effective;
  const canvas = document.messages.canvases[target.canvasId];
  return canvas === undefined
    ? {}
    : appearanceOverridesBetween(canvas.appearance, effective);
}

function backgroundChoice(appearance: AppearanceConfig): string {
  return appearance.background.kind === "safe-color"
    ? appearance.background.token
    : appearance.background.kind;
}

function appearanceTargetKey(target: MessagesAppearanceTarget): string {
  return target.scope === "panel"
    ? `${target.accountId}:${target.canvasId}:${target.panelId}`
    : target.scope === "canvas"
      ? `${target.accountId}:${target.canvasId}`
      : `${target.accountId}:${target.scope}`;
}

function appearanceTargetLabel(
  document: UiLayoutDocument,
  target: MessagesAppearanceTarget,
  copy: {
    appearanceDefaultsTarget: string;
    appearanceClassicTarget: string;
    appearanceCanvasTarget: (name: string) => string;
    appearancePanelTarget: string;
  },
): string {
  if (target.scope === "defaults") return copy.appearanceDefaultsTarget;
  if (target.scope === "classic") return copy.appearanceClassicTarget;
  const canvas = document.messages.canvases[target.canvasId];
  return target.scope === "panel"
    ? copy.appearancePanelTarget
    : copy.appearanceCanvasTarget(canvas?.name ?? "");
}

function bubbleOptions(copy: {
  appearanceNeutral: string;
  appearanceSoft: string;
  appearanceAccent: string;
}) {
  return [
    { value: "neutral", label: copy.appearanceNeutral },
    { value: "soft", label: copy.appearanceSoft },
    { value: "accent", label: copy.appearanceAccent },
  ];
}
