// "Create your first Space" (owner 2026-11-27): one window with each look's
// own art, "Make my own" and the seven bundled starter templates, then a
// second step for the name and optional icon. A template is a v1 plan and
// goes through the one applier; "Make my own" keeps the ordinary Create Space
// flow. The view is in `FirstSpaceDialogView.tsx`.

import { useEffect, useReducer, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../../app/router/routeDescriptors";
import { useSpaceTravel } from "../../../app/shell/spaceTravel";
import { useI18n } from "../../../i18n/I18nProvider";
import type { Locale } from "../../../i18n/locale";
import { toast } from "../../../shared/ui/overlay/toast";
import { PhotoCropDialog } from "../../../shared/ui/photo/PhotoCropDialog";
import { useObjectUrl } from "../../../shared/ui/photo/useObjectUrl";
import { announceMessage } from "../../../shared/ui/primitive/liveAnnouncer";

import {
  attemptCreateSpace,
  CREATE_SPACE_START,
  createSpaceReducer,
  spaceIconChoice,
  spaceNameError,
} from "../../scopedSpaces/scopedCreateSpaceFlow";
import { SCOPED_SPACE_LIST_KEY } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { spaceIconSpec } from "../../scopedSpaces/spaceIconPhoto";
import { iconFromAvatar } from "../../spaceTemplates/icon";
import { createSpaceFromTemplatePlan } from "../../spaceTemplates/applySpaceTemplate";
import type { SpaceTemplatePlan } from "../../spaceTemplates/format";

import { FirstSpaceDialogView } from "./FirstSpaceDialogView";
import {
  templateDraftForLanguage,
  withTemplateLanguage,
} from "./firstSpaceTemplateLanguage";
import type { FirstSpaceChoice, FirstSpaceStep, FirstSpaceTemplateId } from "./firstRunModel";

export function FirstSpaceDialog({
  accountId,
  open,
  firstRun = false,
  onClose,
  onJoin,
  onImportTemplate,
  onImportDiscord,
  portal,
}: {
  accountId: string;
  open: boolean;
  /** The account has no Space: the window says "Create your first Space". */
  firstRun?: boolean;
  /** Closes the window; the host remembers the dismissal. */
  onClose(): void;
  onJoin(): void;
  /** Leaves for the v1 template import; omitted where that dialog is not hosted. */
  onImportTemplate?(): void;
  /** Leaves for the existing Discord-template import; omitted where that dialog is not hosted. */
  onImportDiscord?(): void;
  /** `false`: a static specimen (markup tests), rendered in place. */
  portal?: boolean;
}) {
  const { localeTag, messages, locale } = useI18n();
  const text = messages.firstSpace;
  const navigate = useNavigate();
  const travel = useSpaceTravel();
  const nameRef = useRef<HTMLInputElement>(null);
  const [step, setStep] = useState<FirstSpaceStep>("list");
  const [choice, setChoice] = useState<FirstSpaceChoice | null>(null);
  const [template, setTemplate] = useState<SpaceTemplatePlan | null>(null);
  const [nameEdited, setNameEdited] = useState(false);
  const [state, dispatch] = useReducer(createSpaceReducer, CREATE_SPACE_START);
  const [busy, setBusy] = useState(false);
  const [picked, setPicked] = useState<File | null>(null);
  const [cropOpen, setCropOpen] = useState(false);
  const previewUrl = useObjectUrl(state.icon?.file ?? null);

  useEffect(() => {
    if (!open) return;
    setStep("list");
    setChoice(null);
    setTemplate(null);
    setNameEdited(false);
    setBusy(false);
    setPicked(null);
    setCropOpen(false);
    dispatch({ kind: "open" });
  }, [open]);

  useEffect(() => {
    if (!open) return undefined;
    const frame = requestAnimationFrame(() => {
      if (step === "details") nameRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [open, step]);

  function startTemplate(id: FirstSpaceTemplateId) {
    const draft = templateDraftForLanguage(locale, id);
    dispatch({ kind: "open" });
    dispatch({ kind: "name", value: draft.name });
    setTemplate(draft.plan);
    setChoice(id);
    setNameEdited(false);
    setStep("details");
  }

  function startOwn() {
    dispatch({ kind: "open" });
    setTemplate(null);
    setChoice("own");
    setNameEdited(false);
    setStep("details");
  }

  function changeTemplateLanguage(next: Locale) {
    if (template === null || choice === null || choice === "own") return;
    const draft = withTemplateLanguage({ plan: template, name: state.name }, next, choice, nameEdited);
    setTemplate(draft.plan);
    if (draft.name !== state.name) dispatch({ kind: "name", value: draft.name });
  }

  function openSpace(spaceId: string) {
    onClose();
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (list?.kind === "spaceList" && list.spaces.some((space) => space.spaceId === spaceId)) {
      travel({ spaceId, keyboard: true });
    } else {
      void navigate(buildSpaceRoute(spaceId), { state: productLocationState(accountId) });
    }
  }

  async function createTemplate(plan: SpaceTemplatePlan) {
    const nameError = spaceNameError(state.name, messages);
    if (nameError !== null) {
      dispatch({ kind: "nameError", message: nameError });
      nameRef.current?.focus();
      return;
    }
    const userIcon = state.icon === null
      ? null
      : await iconFromAvatar({
          mediaType: "image/png",
          dataBase64: state.icon.avatarBase64,
          pixelWidth: 0,
          pixelHeight: 0,
        });
    let result;
    try {
      result = await createSpaceFromTemplatePlan(plan, state.name, userIcon);
    } catch {
      toast.show({ tone: "danger", title: text.createFailed });
      return;
    }
    if (!result.ok) {
      toast.show({
        tone: "danger",
        title: text.createFailed,
        description: messages.scopedSpaces.errorMessage(result.errorCode),
      });
      return;
    }
    if (result.missing.length > 0) {
      const names = new Intl.ListFormat(localeTag, { type: "conjunction" }).format(result.missing);
      toast.show({ tone: "warning", title: text.templateMissingTitle, description: text.templateMissing(names) });
    }
    openSpace(result.spaceId);
  }

  async function create() {
    if (choice === null || busy) return;
    setBusy(true);
    try {
      if (template !== null) {
        await createTemplate(template);
        return;
      }
      const attempt = await attemptCreateSpace(state, messages);
      if (attempt.kind === "nameError") {
        dispatch({ kind: "nameError", message: attempt.message });
        nameRef.current?.focus();
        return;
      }
      if (attempt.kind === "failed") {
        toast.show({ tone: "danger", title: text.createFailed, description: attempt.message });
        return;
      }
      dispatch({
        kind: "created",
        progress: attempt.progress,
        admissionError: attempt.admissionError,
        iconError: attempt.iconError,
      });
      if (attempt.defaultChannelsErrorCode !== null) {
        toast.show({
          tone: "warning",
          title: messages.createForms.defaultChannelsFailedTitle,
          description: messages.createForms.defaultChannelsFailed(
            messages.scopedSpaces.errorMessage(attempt.defaultChannelsErrorCode),
          ),
        });
      }
      const stepError = attempt.admissionError ?? attempt.iconError;
      if (stepError !== null) {
        announceMessage(stepError);
        return;
      }
      openSpace(attempt.progress.spaceId);
    } finally {
      setBusy(false);
    }
  }

  // The dialog stays the same window through both steps; Back returns to the
  // list without stacking a second modal.
  return (
    <>
      <FirstSpaceDialogView
        open={open}
        firstRun={firstRun}
        step={step}
        choice={choice}
        template={template}
        state={state}
        previewUrl={previewUrl}
        busy={busy}
        nameRef={nameRef}
        portal={portal}
        onChooseTemplate={startTemplate}
        onChooseOwn={startOwn}
        onBack={() => setStep("list")}
        onNameChange={(value) => {
          setNameEdited(true);
          dispatch({ kind: "name", value });
        }}
        onTemplateLocaleChange={changeTemplateLanguage}
        onAdmissionChange={(value) => dispatch({ kind: "admission", value })}
        onIconPick={(file) => {
          setPicked(file);
          setCropOpen(true);
        }}
        onIconRemove={() => dispatch({ kind: "iconRemoved" })}
        onJoin={onJoin}
        onImportTemplate={onImportTemplate}
        onImportDiscord={onImportDiscord}
        onCreate={() => void create()}
        onClose={() => {
          if (busy) return;
          if (state.created === null) onClose();
          else openSpace(state.created.spaceId);
        }}
      />
      <PhotoCropDialog
        open={cropOpen}
        file={picked}
        title={messages.photos.spaceCropTitle}
        applyLabel={messages.photos.spaceUse}
        spec={spaceIconSpec}
        onApply={async (photo) => {
          const icon = spaceIconChoice(photo);
          if (icon === null) return { ok: false, message: messages.photos.encodeError("unsupported") };
          dispatch({ kind: "icon", icon });
          return { ok: true };
        }}
        onFileChange={setPicked}
        onClose={() => setCropOpen(false)}
      />
    </>
  );
}
