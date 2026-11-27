// Import a v1 Space template: a file, a `yappers-template:` link, a
// `github:owner/repo/path` path or an https JSON link. The file is parsed and
// bounded before anything is created; an https/GitHub fetch goes through the
// host's safe fetcher, after the same privacy notice the sticker import uses.
// The preview shows the plan, then the name step creates it through the one
// applier.

import { FileInput, Link2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { spaceTemplateLinkFetch } from "../../bridge/spaceTemplatesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { useObjectUrl } from "../../shared/ui/photo/useObjectUrl";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { createSpaceFromTemplatePlan } from "./applySpaceTemplate";
import {
  SPACE_TEMPLATE_MAX_BYTES,
  type SpaceTemplateErrorCode,
  type SpaceTemplatePlan,
} from "./format";
import { iconBlob } from "./icon";
import { parseSpaceTemplate } from "./parseSpaceTemplate";
import { spaceTemplateCounts, spaceTemplateInputPlan } from "./importSpaceTemplateModel";
import { spaceNameError } from "../scopedSpaces/scopedCreateSpaceFlow";

type Step = "input" | "privacy" | "loading" | "preview" | "name" | "applying";

interface Parsed {
  plan: SpaceTemplatePlan;
}

function withPlan(text: string): Parsed | SpaceTemplateErrorCode {
  const parsed = parseSpaceTemplate(text);
  return parsed.ok ? { plan: parsed.plan } : parsed.code;
}

export function ImportSpaceTemplateDialog({
  accountId,
  open,
  onClose,
  portal,
}: {
  accountId: string;
  open: boolean;
  onClose(): void;
  portal?: boolean;
}) {
  const { locale, messages } = useI18n();
  const text = messages.spaceTemplates;
  const navigate = useNavigate();
  const travel = useSpaceTravel();
  const { settings } = useConnectionPrivacy();
  const [step, setStep] = useState<Step>("input");
  const [link, setLink] = useState("");
  const [host, setHost] = useState("");
  const [plan, setPlan] = useState<SpaceTemplatePlan | null>(null);
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [fileError, setFileError] = useState<string | null>(null);
  const pictures = useMemo(() => (plan?.icon === null || plan?.icon === undefined ? null : iconBlob(plan.icon)), [plan]);
  const pictureUrl = useObjectUrl(pictures);

  useEffect(() => {
    if (!open) return;
    setStep("input");
    setLink("");
    setHost("");
    setPlan(null);
    setName("");
    setNameError(null);
    setError(null);
    setFileError(null);
  }, [open]);

  useEffect(() => {
    if (step !== "loading") return undefined;
    let live = true;
    spaceTemplateLinkFetch(link).then(
      (response) => {
        if (!live) return;
        const parsed = withPlan(response.text);
        if (typeof parsed === "string") {
          setError(text.error(parsed));
          setStep("input");
          return;
        }
        setPlan(parsed.plan);
        setName(parsed.plan.name);
        setHost(response.host);
        setStep("preview");
      },
      (failure: unknown) => {
        if (!live) return;
        setError(text.fetchError(commandErrorCode(failure)));
        setStep("input");
      },
    );
    return () => {
      live = false;
    };
  }, [link, step, text]);

  function accept(textValue: string) {
    const parsed = withPlan(textValue);
    if (typeof parsed === "string") {
      setError(text.error(parsed));
      setStep("input");
      return;
    }
    setPlan(parsed.plan);
    setName(parsed.plan.name);
    setError(null);
    setStep("preview");
  }

  function chooseFile(files: FileList) {
    const file = files[0];
    if (file === undefined) return;
    setFileError(null);
    setError(null);
    if (file.size > SPACE_TEMPLATE_MAX_BYTES) {
      setFileError(text.fileTooLarge);
      return;
    }
    void file.text().then(accept, () => setFileError(text.fileReadFailed));
  }

  function submitLink() {
    const input = spaceTemplateInputPlan(link);
    if (input.kind === "invalid") {
      setError(text.error("link"));
      return;
    }
    setError(null);
    if (input.kind === "embedded") {
      accept(input.text);
      return;
    }
    if (settings?.connectionPrivacy !== "standard" || settings.readFailed === true) {
      setHost(input.host);
      setStep("privacy");
      return;
    }
    setStep("loading");
  }

  function continueFromPreview() {
    if (plan === null) return;
    setStep("name");
  }

  async function create() {
    if (plan === null) return;
    const nameFailure = spaceNameError(name, messages);
    if (nameFailure !== null) {
      setNameError(nameFailure);
      return;
    }
    setStep("applying");
    let result;
    try {
      result = await createSpaceFromTemplatePlan(plan, name);
    } catch {
      toast.show({ tone: "danger", title: text.applyFailed });
      setStep("name");
      return;
    }
    if (!result.ok) {
      toast.show({
        tone: "danger",
        title: text.applyFailed,
        description: commandErrorMessage(locale, result.errorCode),
      });
      setStep("name");
      return;
    }
    if (result.missing.length > 0) {
      toast.show({
        tone: "warning",
        title: text.missingTitle,
        description: text.missingItems(result.missing.join(", ")),
      });
    }
    toast.show({ tone: "positive", title: text.applied });
    onClose();
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (list?.kind === "spaceList" && list.spaces.some((space) => space.spaceId === result.spaceId)) {
      travel({ spaceId: result.spaceId, keyboard: true });
    } else {
      void navigate(buildSpaceRoute(result.spaceId), { state: productLocationState(accountId) });
    }
  }

  const busy = step === "loading" || step === "applying";
  const counts = plan === null ? null : spaceTemplateCounts(plan);
  const footer = (() => {
    if (step === "input") {
      return (
        <>
          <HubButton type="button" variant="secondary" onClick={onClose}>{messages.common.cancel}</HubButton>
          <HubButton type="button" variant="primary" disabled={link.trim() === ""} onClick={submitLink}>
            {text.preview}
          </HubButton>
        </>
      );
    }
    if (step === "privacy") {
      return (
        <>
          <HubButton type="button" variant="secondary" onClick={() => setStep("input")}>{messages.common.cancel}</HubButton>
          <HubButton type="button" variant="primary" onClick={() => setStep("loading")}>{text.privacyContinue}</HubButton>
        </>
      );
    }
    if (step === "preview") {
      return (
        <>
          <HubButton type="button" variant="secondary" onClick={() => setStep("input")}>{text.back}</HubButton>
          <HubButton type="button" variant="primary" onClick={continueFromPreview}>{text.continueLabel}</HubButton>
        </>
      );
    }
    if (step === "name") {
      return (
        <>
          <HubButton type="button" variant="secondary" onClick={() => setStep("preview")}>{text.back}</HubButton>
          <HubButton type="button" variant="primary" onClick={() => void create()}>{text.apply}</HubButton>
        </>
      );
    }
    return undefined;
  })();

  return (
    <HubDialog
      open={open}
      onClose={() => {
        if (!busy) onClose();
      }}
      title={text.importTitle}
      closeLabel={messages.common.close}
      size="lg"
      busy={busy}
      dismissLocked={busy}
      feedback={error === null ? undefined : <span role="alert">{error}</span>}
      footer={footer}
      portal={portal}
    >
      {step === "input" && (
        <div data-scope="space-template" data-part="import" className="hub-space-template-import">
          <HubField label={text.linkLabel} description={text.importHint} messageLines={2}>
            <HubTextArea
              rowsMin={2}
              rowsMax={5}
              value={link}
              aria-label={text.linkLabel}
              placeholder={text.linkPlaceholder}
              onChange={(event) => {
                setLink(event.target.value);
                setError(null);
              }}
            />
          </HubField>
          <HubFileTrigger
            label={text.chooseFile}
            icon={<FileInput aria-hidden="true" size={14} />}
            accept=".json,application/json"
            onFiles={chooseFile}
          />
          {fileError !== null && <p role="alert" data-type="caption">{fileError}</p>}
        </div>
      )}
      {step === "privacy" && (
        <div data-scope="space-template" data-part="privacy" className="hub-space-template-import">
          <p>{text.privacyTitle(host)}</p>
          <p data-type="caption">{text.privacyBody}</p>
        </div>
      )}
      {step === "loading" && <HubLoading size="inline" label={text.loading} step={text.loading} />}
      {step === "preview" && plan !== null && (
        <div data-scope="space-template" data-part="preview" className="hub-space-template-preview">
          <div data-scope="space-template" data-part="identity" className="hub-space-template-identity">
            {pictureUrl !== null && <img src={pictureUrl} alt="" width={48} height={48} />}
            <div>
              <h3 data-type="row-title">{plan.name}</h3>
              <p data-type="caption">{plan.description}</p>
            </div>
          </div>
          {counts !== null && (
            <>
              <p data-type="caption">
                {text.countChannels(counts.channels)} · {text.countCategories(counts.categories)} ·{" "}
                {text.countRoles(counts.roles)}
              </p>
              <p data-type="caption">
                {text.channelKinds(counts.text, counts.voice, counts.forum)}
              </p>
            </>
          )}
          <p data-type="caption">
            {text.automodHeading}: {plan.automod === null ? text.automodOff : text.included}
          </p>
          {plan.suggestedBots.length > 0 && (
            <section data-scope="space-template" data-part="bots" className="hub-space-template-bots">
              <h3 data-type="row-title">{text.suggestedBotsHeading}</h3>
              <ul>
                {plan.suggestedBots.map((bot) => (
                  <li key={`${bot.source}:${bot.name}`}>
                    <span data-type="body">{bot.name}</span>
                    <span data-type="caption">{bot.why}</span>
                    <span data-type="meta">{text.addLater}</span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {plan.stickerPacks.length > 0 && (
            <p data-type="caption">
              {text.stickerPacksHeading}: {plan.stickerPacks.length}
            </p>
          )}
        </div>
      )}
      {step === "name" && plan !== null && (
        <div data-scope="space-template" data-part="name" className="hub-space-template-import">
          <HubField label={text.nameLabel} error={nameError} messageLines={1} required>
            <HubTextField
              value={name}
              maxLength={128}
              onChange={(event) => {
                setName(event.target.value);
                setNameError(null);
              }}
            />
          </HubField>
        </div>
      )}
      {step === "applying" && <HubLoading size="inline" label={text.applying} step={text.applying} />}
    </HubDialog>
  );
}
