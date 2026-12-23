// The first-Space window's frame (decision 2026-11-27): each look's own art on
// the left, the chooser or the details on the right, one footer. The
// connected dialog owns the state and the creation; this view only renders.

import { ArrowLeft } from "lucide-react";
import { useEffect, useId, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import type { Locale } from "../../../i18n/locale";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { useDecor } from "../../../shared/theme/decorSlots";
import { HubDialog } from "../../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../../shared/ui/primitive/HubButton";

import type { CreateSpaceState } from "../../scopedSpaces/scopedCreateSpaceFlow";

import { FirstSpaceChooser } from "./FirstSpaceChooser";
import { FirstSpaceDetails } from "./FirstSpaceDetails";
import "./firstSpaceMobile.css";
import type {
  FirstSpaceChoice,
  FirstSpaceStep,
  FirstSpaceTemplateId,
} from "./firstRunModel";
import type { SpaceTemplatePlan } from "../../spaceTemplates/format";

/** The window as `step` shows it, presentational (the dialog holds the state). */
export function FirstSpaceDialogView({
  open,
  firstRun = false,
  step,
  choice,
  template,
  state,
  previewUrl,
  busy,
  nameRef,
  portal,
  onChooseTemplate,
  onChooseOwn,
  onBack,
  onNameChange,
  onTemplateLocaleChange,
  onAdmissionChange,
  onIconPick,
  onIconRemove,
  onJoin,
  onImportTemplate,
  onImportDiscord,
  onCreate,
  onClose,
}: {
  open: boolean;
  firstRun?: boolean;
  step: FirstSpaceStep;
  choice: FirstSpaceChoice | null;
  template: SpaceTemplatePlan | null;
  state: CreateSpaceState;
  previewUrl: string | null;
  busy: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  portal?: boolean;
  onChooseTemplate(id: FirstSpaceTemplateId): void;
  onChooseOwn(): void;
  onBack(): void;
  onNameChange(value: string): void;
  onTemplateLocaleChange(locale: Locale): void;
  onAdmissionChange(value: ScopedJoinPolicy): void;
  onIconPick(file: File): void;
  onIconRemove(): void;
  onJoin(): void;
  onImportTemplate?(): void;
  onImportDiscord?(): void;
  onCreate(): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.firstSpace;
  const form = messages.createForms;
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const PreviewArt = useDecor("PreviewArt");
  const Wordmark = useDecor("Wordmark");
  const formId = useId();
  const firstRowRef = useRef<HTMLButtonElement>(null);
  const details = step === "details" && choice !== null;

  useEffect(() => {
    if (!open || step !== "list") return undefined;
    const frame = requestAnimationFrame(() => firstRowRef.current?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, [open, step]);

  const footer = details ? (
    <>
      <HubButton
        type="button"
        variant="secondary"
        disabled={busy || state.created !== null}
        onClick={onBack}
      >
        <ArrowLeft aria-hidden="true" size={14} />
        {text.back}
      </HubButton>
      <HubButton type="submit" form={formId} variant="primary" state={busy ? "busy" : "idle"}>
        {state.created === null ? text.create : form.tryAgain}
      </HubButton>
    </>
  ) : (
    <HubButton type="button" variant="link" className="hub-first-space-join" onClick={onJoin}>
      {text.joinInvite}
    </HubButton>
  );

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={details ? text.detailsTitle : firstRun ? text.title : text.titleLater}
      description={details ? text.detailsBenefit : text.benefit}
      size="xl"
      mobilePresentation="compact"
      titleWrap
      closeLabel={messages.common.close}
      dismissLocked={busy}
      footer={footer}
      portal={portal}
      contentProps={{ "data-first-space": "", "data-step": step }}
    >
      <div data-scope="first-space" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-first-space hub-has-part hub-part-art"
      >
        <span data-scope="first-space" data-part="glow" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-glow" />
        <span data-scope="first-space" data-part="art-frame" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-art-frame">
          <PreviewArt look={look} form="window" />
        </span>
        <span data-scope="first-space" data-part="art-mark" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-art-mark">
          <Wordmark size="lg" />
        </span>
      </div>
      <div data-scope="first-space" data-part="panel" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-panel">
        {details ? (
          <FirstSpaceDetails
            formId={formId}
            choice={choice}
            template={template}
            state={state}
            previewUrl={previewUrl}
            busy={busy}
            nameRef={nameRef}
            onNameChange={onNameChange}
            onTemplateLocaleChange={onTemplateLocaleChange}
            onAdmissionChange={onAdmissionChange}
            onIconPick={onIconPick}
            onIconRemove={onIconRemove}
            onCreate={onCreate}
          />
        ) : (
          <FirstSpaceChooser
            firstRowRef={firstRowRef}
            onChooseOwn={onChooseOwn}
            onChooseTemplate={onChooseTemplate}
            onImportTemplate={onImportTemplate}
            onImportDiscord={onImportDiscord}
          />
        )}
      </div>
    </HubDialog>
  );
}
