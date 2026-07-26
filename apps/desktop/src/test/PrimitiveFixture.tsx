import { CircleDashed, Info, Search } from "lucide-react";
import { AlertIcon, CloseIcon } from "../shared/ui/icons/HubIcons";
import { useRef, useState } from "react";

import { GlassSurface, SolidSurface } from "../shared/ui/material/Surfaces";
import { HubMotionReveal } from "../shared/ui/motion/HubMotionReveal";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubCombobox } from "../shared/ui/primitive/HubCombobox";
import { HubEmptyState } from "../shared/ui/primitive/HubEmptyState";
import { HubField } from "../shared/ui/primitive/HubField";
import {
  HubContextMenu,
  HubMenu,
  type HubMenuItem,
} from "../shared/ui/primitive/HubMenu";
import { HubPortal } from "../shared/ui/primitive/HubPortal";
import { HubRibbon } from "../shared/ui/primitive/HubRibbon";
import { HubRow } from "../shared/ui/primitive/HubRow";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import { HubTooltip } from "../shared/ui/primitive/HubTooltip";
import { useDismissibleLayer } from "../shared/ui/primitive/useDismissibleLayer";
import "./primitiveFixture.css";
import { primitiveFixtureMessages as copy } from "./primitiveFixtureMessages";

type ModalVariant = "explicit" | "fallback" | "empty" | "busy" | "removed-origin";

export function PrimitiveFixture() {
  const [selection, setSelection] = useState<string>(copy.menuFirst);
  const [modalVariant, setModalVariant] = useState<ModalVariant | null>(null);
  const [motionVisible, setMotionVisible] = useState(false);
  const menuItems: HubMenuItem[] = [
    {
      id: "open",
      label: copy.menuFirst,
      onSelect: () => setSelection(copy.menuFirst),
    },
    {
      id: "duplicate",
      label: copy.menuSecond,
      onSelect: () => setSelection(copy.menuSecond),
    },
    {
      id: "unavailable",
      label: copy.menuUnavailable,
      disabled: true,
      onSelect: () => undefined,
    },
  ];

  return (
    <main className="primitive-fixture">
      <header className="primitive-fixture-header">
        <div>
          <h1>{copy.fixtureTitle}</h1>
          <p>{copy.fixtureDetail}</p>
        </div>
        <HubTooltip label={copy.iconTooltip}>
          <HubIconButton type="button" label={copy.iconAction}>
            <Search aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
      </header>

      <div className="primitive-fixture-grid">
        <SolidSurface as="section" className="primitive-fixture-section">
          <h2>{copy.surfaces}</h2>
          <p>{copy.solidSurface}</p>
          <GlassSurface material="soft" className="primitive-fixture-glass">
            {copy.softGlassSurface}
          </GlassSurface>
          <GlassSurface
            material="interactive"
            className="primitive-fixture-glass"
          >
            {copy.interactiveGlassSurface}
          </GlassSurface>
        </SolidSurface>

        <GlassSurface
          as="section"
          material="floating"
          className="primitive-fixture-section primitive-fixture-controls"
        >
          <h2>{copy.controls}</h2>
          <div className="primitive-fixture-actions">
            <HubButton variant="primary" type="button">
              {copy.primaryAction}
            </HubButton>
            <HubButton type="button">{copy.secondaryAction}</HubButton>
            <HubMenu label={copy.menuTrigger} items={menuItems} />
          </div>
          <HubField label={copy.fieldLabel} hint={copy.fieldHint}>
            <input placeholder={copy.fieldPlaceholder} />
          </HubField>
          <HubField label={copy.comboboxLabel}>
            <HubCombobox
              options={copy.comboboxOptions}
              triggerLabel={copy.comboboxTriggerLabel}
              defaultValue={copy.comboboxOptions[0]}
            />
          </HubField>
          <HubContextMenu
            label={copy.contextLabel}
            items={menuItems}
          >
            <span>{copy.contextTarget}</span>
          </HubContextMenu>
          <p className="primitive-fixture-selection" role="status">
            {copy.selected(selection)}
          </p>
        </GlassSurface>

        <SolidSurface as="section" className="primitive-fixture-section">
          <h2>{copy.feedback}</h2>
          <div className="primitive-fixture-skeleton" aria-hidden="true">
            <HubSkeleton shape="avatar" />
            <span>
              <HubSkeleton shape="line" width="medium" />
              <HubSkeleton shape="line" width="long" />
            </span>
          </div>
          <HubStatus
            variant="pending"
            icon={<CircleDashed aria-hidden="true" size={16} />}
          >
            {copy.pendingSample}
          </HubStatus>
          <HubStatus
            variant="warning"
            icon={<AlertIcon aria-hidden="true" size={16} />}
          >
            {copy.warningSample}
          </HubStatus>
          <HubRibbon
            title={copy.ribbonTitle}
            tone="warning"
            icon={<AlertIcon aria-hidden="true" size={16} />}
          >
            <p>{copy.ribbonDetail}</p>
          </HubRibbon>
          <HubButton type="button" onClick={() => setModalVariant("explicit")}>
            <Info aria-hidden="true" size={16} />
            {copy.modalTrigger}
          </HubButton>
          <HubButton type="button" onClick={() => setModalVariant("fallback")}>
            {copy.fallbackModalTrigger}
          </HubButton>
          <HubButton type="button" onClick={() => setModalVariant("empty")}>
            {copy.emptyModalTrigger}
          </HubButton>
          <HubButton type="button" onClick={() => setModalVariant("busy")}>
            {copy.busyModalTrigger}
          </HubButton>
          {modalVariant !== "removed-origin" && (
            <HubButton
              type="button"
              onClick={() => setModalVariant("removed-origin")}
            >
              {copy.removedOriginModalTrigger}
            </HubButton>
          )}
          <HubButton
            type="button"
            aria-expanded={motionVisible}
            onClick={() => setMotionVisible((value) => !value)}
          >
            {motionVisible ? copy.hideMotion : copy.showMotion}
          </HubButton>
          <HubMotionReveal visible={motionVisible}>
            <div className="primitive-motion-sample">{copy.motionSample}</div>
          </HubMotionReveal>
        </SolidSurface>
      </div>

      <SolidSurface as="section" className="primitive-content-matrix">
        <div className="primitive-type-sample">
          <h2>{copy.typeTitle}</h2>
          <p>{copy.typeEnglish}</p>
          <p lang="tr">{copy.typeTurkish}</p>
        </div>
        <HubRow>
          <HubAvatar label={copy.avatarLabel} fallback={copy.avatarFallback} />
          <div>
            <strong>{copy.rowTitle}</strong>
            <p>{copy.rowDetail}</p>
          </div>
        </HubRow>
        <HubEmptyState
          title={copy.emptyTitle}
          description={copy.emptyDetail}
        />
      </SolidSurface>

      {modalVariant !== null && (
        <FixtureModal
          variant={modalVariant}
          onClose={() => setModalVariant(null)}
        />
      )}
    </main>
  );
}

function FixtureModal({
  variant,
  onClose,
}: {
  variant: ModalVariant;
  onClose(): void;
}) {
  const dialog = useRef<HTMLElement>(null);
  useDismissibleLayer({
    container: dialog,
    onDismiss: onClose,
    disabled: variant === "busy",
    modal: true,
  });
  const title =
    variant === "fallback"
      ? copy.fallbackModalTitle
      : variant === "empty"
        ? copy.emptyModalTitle
        : variant === "busy"
          ? copy.busyModalTitle
          : variant === "removed-origin"
            ? copy.removedOriginModalTitle
            : copy.modalTitle;

  return (
    <HubPortal>
      <div
        className="primitive-modal-backdrop"
        role="presentation"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) onClose();
        }}
      >
        <GlassSurface
          as="section"
          surfaceRef={dialog}
          material="floating"
          className="primitive-modal"
          role="dialog"
          aria-modal="true"
          aria-labelledby="primitive-modal-title"
          tabIndex={-1}
        >
          <div className="primitive-modal-title">
            <h2 id="primitive-modal-title">{title}</h2>
            {variant !== "empty" && variant !== "busy" && (
              <HubIconButton
                type="button"
                size="compact"
                label={copy.modalClose}
                onClick={onClose}
                data-hub-initial-focus={
                  variant === "explicit" || variant === "removed-origin"
                    ? ""
                    : undefined
                }
              >
                <CloseIcon aria-hidden="true" size={18} />
              </HubIconButton>
            )}
          </div>
          <p>{copy.modalDetail}</p>
          {variant === "busy" ? (
            <>
              <HubButton type="button">{copy.busyFirst}</HubButton>
              <HubButton type="button">{copy.busyLast}</HubButton>
            </>
          ) : variant !== "empty" ? (
            <HubButton variant="primary" type="button" onClick={onClose}>
              {copy.modalClose}
            </HubButton>
          ) : null}
        </GlassSurface>
      </div>
    </HubPortal>
  );
}
