import { ChevronDown, ImagePlus, RotateCcw, Undo2 } from "lucide-react";
import { BusyIcon, CloseIcon } from "../../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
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
import { utilityStore } from "../../../state/utility/utilityStore";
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
  const { messages } = useI18n();
  const commitAppearance = useUiLayoutStore(
    (state) => state.commitAppearance,
  );
  const resolved =
    resolveAppearanceTarget(document, target) ?? createDefaultAppearance();
  const [draft, setDraft] = useState<AppearanceConfig>(resolved);
  const draftRef = useRef(draft);
  const generation = useRef(0);
  const [undoEntry, setUndoEntry] = useState<UndoEntry | null>(null);
  const undoRef = useRef<UndoEntry | null>(null);
  const pendingIntent = useRef<PendingAppearanceIntent | null>(null);
  const [importState, setImportState] = useState<ImportState>({
    status: "idle",
  });
  const [imageImportOpening, setImageImportOpening] = useState(true);
  const importGeneration = useRef(0);
  const targetKey = appearanceTargetKey(target);

  useEffect(() => {
    let active = true;
    const next =
      resolveAppearanceTarget(document, target) ?? createDefaultAppearance();
    draftRef.current = next;
    setDraft(next);
    generation.current = 0;
    undoRef.current = null;
    setUndoEntry(null);
    pendingIntent.current = null;
    setImportState({ status: "idle" });
    setImageImportOpening(true);
    importGeneration.current += 1;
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
      utilityStore.getState().clearAppearancePreview(sessionId);
      void managedBackgroundLifecycle.closeSession({
        accountId: target.accountId,
        sessionId,
      });
    };
  }, [sessionId, targetKey]);

  useEffect(() => {
    if (readAppearanceLayer(document, target) === null) onClose();
  }, [document, onClose, target, targetKey]);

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

  function preview(next: AppearanceConfig): boolean {
    if (!publishSessionProtection(next)) return false;
    draftRef.current = next;
    setDraft(next);
    generation.current += 1;
    utilityStore.getState().previewAppearance({
      ownerSessionId: sessionId,
      generation: generation.current,
      target,
      appearance: next,
    });
    return true;
  }

  async function commit(
    next: AppearanceConfig,
    importReadyAfterCommit = false,
  ): Promise<boolean> {
    if (!ownsAppearanceSession(sessionId, target)) return false;
    const current = readAppearanceLayer(document, target);
    if (current === null) return false;
    return persistIntent({
      target,
      expectedLayer: persistedAppearance(document, target, next),
      undoAfterCommit: {
        target,
        appearance: structuredClone(current),
      },
      importReadyAfterCommit,
    });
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
      undoAfterCommit: {
        target,
        appearance: structuredClone(current),
      },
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
    const next = {
      ...draftRef.current,
      background: createManagedImageBackground(result.asset.assetId),
    };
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
    if (
      pendingIntent.current !== null &&
      pendingIntent.current !== intent
    ) {
      return;
    }
    const next =
      resolveAppearanceTarget(committed, target) ?? draftRef.current;
    if (!publishSessionProtection(next, intent.undoAfterCommit, null)) return;
    pendingIntent.current = null;
    undoRef.current = intent.undoAfterCommit;
    setUndoEntry(intent.undoAfterCommit);
    draftRef.current = next;
    setDraft(next);
    utilityStore.getState().clearAppearancePreview(sessionId);
    if (intent.importReadyAfterCommit) {
      setImportState({ status: "ready" });
    }
  }

  function select<Key extends keyof AppearanceConfig>(
    key: Key,
    value: AppearanceConfig[Key],
  ) {
    const next = { ...draftRef.current, [key]: value };
    if (!preview(next)) return;
    void commit(next);
  }

  function range<Key extends keyof AppearanceConfig>(
    key: Key,
    value: number,
  ) {
    preview({ ...draftRef.current, [key]: value });
  }

  return (
    <aside
      className="messages-appearance-inspector"
      aria-labelledby="messages-appearance-title"
      data-appearance-target={target.scope}
    >
      <header>
        <div>
          <span>{messages.messages.appearanceEyebrow}</span>
          <h2 id="messages-appearance-title">
            {messages.messages.appearanceTitle}
          </h2>
          <p>{appearanceTargetLabel(document, target, messages.messages)}</p>
        </div>
        <HubIconButton
          label={messages.messages.appearanceClose}
          onClick={onClose}
        >
          <CloseIcon aria-hidden="true" size={18} />
        </HubIconButton>
      </header>
      <div className="messages-appearance-controls">
        <SelectField
          label={messages.messages.appearanceMaterial}
          value={draft.material}
          options={[
            ["solid", messages.messages.appearanceSolid],
            ["soft-glass", messages.messages.appearanceSoftGlass],
          ]}
          onChange={(value) =>
            select("material", value as AppearanceConfig["material"])
          }
        />
        <SelectField
          label={messages.messages.appearanceBackground}
          value={backgroundChoice(draft)}
          options={[
            ["none", messages.messages.appearanceBackgroundNone],
            ["canvas", messages.messages.appearanceBackgroundCanvas],
            ["muted", messages.messages.appearanceBackgroundMuted],
            ["accent", messages.messages.appearanceBackgroundAccent],
            ...(draft.background.kind === "managed-image"
              ? [
                  [
                    "managed-image",
                    messages.messages.appearanceManagedImage,
                  ] as const,
                ]
              : []),
          ]}
          onChange={(value) =>
            select(
              "background",
              value === "none"
                ? { kind: "none" }
                : value === "managed-image"
                  ? draft.background
                  : {
                      kind: "safe-color",
                      token: value as "canvas" | "muted" | "accent",
                    },
            )
          }
        />
        <label className="messages-background-import">
          <span>{messages.messages.appearanceImportBackground}</span>
          <input
            className="messages-background-file-input"
            type="file"
            accept="image/jpeg,image/png,image/webp"
            disabled={
              imageImportOpening || importState.status === "importing"
            }
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = "";
              if (file !== undefined) void importBackground(file);
            }}
          />
          <span>
            {importState.status === "importing" ? (
              <>
                <BusyIcon
                  className="button-spinner"
                  aria-hidden="true"
                  size={15}
                />
                {messages.messages.appearanceImportingBackground}
              </>
            ) : (
              <>
                <ImagePlus aria-hidden="true" size={15} />
                {messages.messages.appearanceChooseBackground}
              </>
            )}
          </span>
        </label>
        {importState.status === "error" && (
          <p className="form-error" role="alert">
            {messages.messages.appearanceImportError(importState.error)}
          </p>
        )}
        {draft.background.kind === "managed-image" && (
          <>
            <SelectField
              label={messages.messages.appearanceImageFit}
              value={draft.background.fit}
              options={[
                ["cover", messages.messages.appearanceImageCover],
                ["contain", messages.messages.appearanceImageContain],
              ]}
              onChange={(value) =>
                select("background", {
                  ...managedBackground(draftRef.current),
                  fit: value as "cover" | "contain",
                })
              }
            />
            <RangeField
              label={messages.messages.appearanceImagePositionX}
              value={draft.background.positionX}
              minimum={0}
              maximum={1}
              step={0.05}
              onInput={(value) =>
                rangeBackground("positionX", value, preview, draftRef)
              }
              onCommit={() => void commit(draftRef.current)}
            />
            <RangeField
              label={messages.messages.appearanceImagePositionY}
              value={draft.background.positionY}
              minimum={0}
              maximum={1}
              step={0.05}
              onInput={(value) =>
                rangeBackground("positionY", value, preview, draftRef)
              }
              onCommit={() => void commit(draftRef.current)}
            />
            <RangeField
              label={messages.messages.appearanceImageDim}
              value={draft.background.dim}
              minimum={0}
              maximum={1}
              step={0.05}
              onInput={(value) =>
                rangeBackground("dim", value, preview, draftRef)
              }
              onCommit={() => void commit(draftRef.current)}
            />
            <RangeField
              label={messages.messages.appearanceImageBlur}
              value={draft.background.blur}
              minimum={0}
              maximum={UI_LAYOUT_MAX_BLUR}
              step={1}
              onInput={(value) =>
                rangeBackground("blur", value, preview, draftRef)
              }
              onCommit={() => void commit(draftRef.current)}
            />
            <SelectField
              label={messages.messages.appearanceImageTint}
              value={draft.background.tint}
              options={[
                ["none", messages.messages.appearanceImageTintNone],
                ["dark", messages.messages.appearanceImageTintDark],
                ["light", messages.messages.appearanceImageTintLight],
              ]}
              onChange={(value) =>
                select("background", {
                  ...managedBackground(draftRef.current),
                  tint: value as "none" | "dark" | "light",
                })
              }
            />
          </>
        )}
        <RangeField
          label={messages.messages.appearanceSurfaceOpacity}
          value={draft.surfaceOpacity}
          minimum={0}
          maximum={1}
          step={0.05}
          onInput={(value) => range("surfaceOpacity", value)}
          onCommit={() => void commit(draftRef.current)}
        />
        <RangeField
          label={messages.messages.appearanceFrameStrength}
          value={draft.frameStrength}
          minimum={0}
          maximum={1}
          step={0.05}
          onInput={(value) => range("frameStrength", value)}
          onCommit={() => void commit(draftRef.current)}
        />
        <SelectField
          label={messages.messages.appearanceFrameTint}
          value={draft.frameTint}
          options={[
            ["neutral", messages.messages.appearanceNeutral],
            ["accent", messages.messages.appearanceAccent],
          ]}
          onChange={(value) =>
            select("frameTint", value as AppearanceConfig["frameTint"])
          }
        />
        <RangeField
          label={messages.messages.appearancePanelRadius}
          value={draft.panelRadius}
          minimum={0}
          maximum={UI_LAYOUT_MAX_RADIUS}
          step={1}
          onInput={(value) => range("panelRadius", value)}
          onCommit={() => void commit(draftRef.current)}
        />
        <SelectField
          label={messages.messages.appearanceIncomingBubble}
          value={draft.incomingBubbleSurface}
          options={bubbleOptions(messages.messages)}
          onChange={(value) =>
            select(
              "incomingBubbleSurface",
              value as AppearanceConfig["incomingBubbleSurface"],
            )
          }
        />
        <SelectField
          label={messages.messages.appearanceOutgoingBubble}
          value={draft.outgoingBubbleSurface}
          options={bubbleOptions(messages.messages)}
          onChange={(value) =>
            select(
              "outgoingBubbleSurface",
              value as AppearanceConfig["outgoingBubbleSurface"],
            )
          }
        />
        <RangeField
          label={messages.messages.appearanceBubbleRadius}
          value={draft.bubbleRadius}
          minimum={0}
          maximum={UI_LAYOUT_MAX_RADIUS}
          step={1}
          onInput={(value) => range("bubbleRadius", value)}
          onCommit={() => void commit(draftRef.current)}
        />
      </div>
      <footer>
        <HubButton
          size="compact"
          onClick={() => void undoLast()}
          disabled={undoEntry === null}
        >
          <Undo2 aria-hidden="true" size={16} />
          {messages.messages.appearanceUndo}
        </HubButton>
        {target.scope === "panel" && (
          <>
            <HubButton size="compact" onClick={() => void resetPanel()}>
              <RotateCcw aria-hidden="true" size={16} />
              {messages.messages.appearanceResetPanel}
            </HubButton>
            <HubButton size="compact" onClick={() => void applyToCanvas()}>
              {messages.messages.appearanceApplyCanvas}
            </HubButton>
          </>
        )}
      </footer>
    </aside>
  );
}

function ownsAppearanceSession(
  sessionId: number,
  target: MessagesAppearanceTarget,
): boolean {
  const inspector = utilityStore.getState().inspector;
  return (
    inspector.status === "open" &&
    inspector.sessionId === sessionId &&
    inspector.descriptor.kind === "messages-appearance" &&
    sameMessagesAppearanceTarget(inspector.descriptor.target, target)
  );
}

function managedBackground(appearance: AppearanceConfig) {
  if (appearance.background.kind !== "managed-image") {
    throw new Error("managed_background_missing");
  }
  return appearance.background;
}

function rangeBackground(
  key: "positionX" | "positionY" | "dim" | "blur",
  value: number,
  preview: (appearance: AppearanceConfig) => void,
  draftRef: { current: AppearanceConfig },
) {
  preview({
    ...draftRef.current,
    background: {
      ...managedBackground(draftRef.current),
      [key]: value,
    },
  });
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
}): [string, string][] {
  return [
    ["neutral", copy.appearanceNeutral],
    ["soft", copy.appearanceSoft],
    ["accent", copy.appearanceAccent],
  ];
}

function SelectField({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: string;
  options: readonly (readonly [string, string])[];
  onChange(value: string): void;
}) {
  return (
    <label>
      <span>{label}</span>
      <span className="messages-appearance-select">
        <select
          aria-label={label}
          value={value}
          onChange={(event) => onChange(event.currentTarget.value)}
        >
          {options.map(([option, text]) => (
            <option key={option} value={option}>
              {text}
            </option>
          ))}
        </select>
        <ChevronDown aria-hidden="true" size={15} />
      </span>
    </label>
  );
}

function RangeField({
  label,
  value,
  minimum,
  maximum,
  step,
  onInput,
  onCommit,
}: {
  label: string;
  value: number;
  minimum: number;
  maximum: number;
  step: number;
  onInput(value: number): void;
  onCommit(): void;
}) {
  return (
    <label>
      <span>
        {label} <output>{value}</output>
      </span>
      <input
        type="range"
        aria-label={label}
        min={minimum}
        max={maximum}
        step={step}
        value={value}
        onInput={(event) => onInput(event.currentTarget.valueAsNumber)}
        onPointerUp={onCommit}
        onKeyUp={(event) => {
          if (event.key.startsWith("Arrow")) onCommit();
        }}
        onBlur={onCommit}
      />
    </label>
  );
}
