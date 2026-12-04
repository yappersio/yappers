// The add link's confirm sheet (`yappers://yapps/add?src=`, round B). Nothing is fetched before
// the person agrees: the sheet first names the link's source and the yappers.io IP notice; then
// the host fetches under the catalog's rules (`webxdc_catalog/link.rs`) and the sheet shows what
// the Yapp says about itself, its version, size and fingerprint, before Add keeps it in My Yapps.
// The trust card still comes when the Yapp first opens in a chat. A link the host would not fetch
// is refused here with the reason, and nothing is requested.

import { refreshSavedYapps } from "./saveToMyYapps";
import { useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { myYappsLinkAdd, myYappsLinkPreview, type MyYappLinkPreview } from "../../bridge/myYappsBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { WebxdcAppIcon } from "./WebxdcCard";
import { closeYappLinkAdd, useWebxdcStore } from "./webxdcStore";
import { yappLinkSource } from "./yappLink";

type Step = { kind: "confirm" } | { kind: "loading" } | { kind: "preview"; preview: MyYappLinkPreview };

function scope(part: string) {
  return {
    "data-scope": "webxdc-link",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-link hub-has-part hub-part-${part}`,
  } as const;
}

export function WebxdcLinkAddDialog() {
  const src = useWebxdcStore((state) => state.linkAdd);
  if (src === null) return null;
  return <LinkAddSheet key={src} src={src} />;
}

function LinkAddSheet({ src }: { src: string }) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const [step, setStep] = useState<Step>({ kind: "confirm" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const valid = yappLinkSource(src) !== null;
  const shown = (() => {
    try {
      const url = new URL(src);
      return `${url.hostname}${url.pathname}`;
    } catch {
      return src;
    }
  })();

  async function fetchPreview() {
    setError(null);
    setStep({ kind: "loading" });
    try {
      // The person read the notice in this sheet: that is the account's answer to it.
      setStep({ kind: "preview", preview: await myYappsLinkPreview(src, true) });
    } catch (failure) {
      setStep({ kind: "confirm" });
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    }
  }

  async function add(preview: MyYappLinkPreview) {
    setBusy(true);
    setError(null);
    try {
      const kept = await myYappsLinkAdd(preview.src);
      void refreshSavedYapps();
      toast.show({ tone: "positive", title: text.linkAdded(kept.name) });
      closeYappLinkAdd();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  const source = (
    <p data-type="caption" {...scope("source")}>
      <span {...scope("source-label")}>{text.linkSourceLabel}</span>{" "}
      <span dir="ltr" {...scope("source-url")}>{shown}</span>
    </p>
  );
  let body;
  let footer = null;
  if (!valid) {
    body = <>{source}<p data-type="body" role="alert" {...scope("refused")}>{text.linkRefused}</p></>;
    footer = <HubButton variant="secondary" onClick={closeYappLinkAdd}>{messages.common.close}</HubButton>;
  } else if (step.kind === "confirm") {
    body = (
      <>
        {source}
        <p data-type="body">{text.privacyText}</p>
        <p data-type="caption">{text.introMadeBy}</p>
      </>
    );
    footer = (
      <>
        <HubButton variant="secondary" onClick={closeYappLinkAdd}>{messages.common.cancel}</HubButton>
        <HubButton variant="primary" onClick={() => void fetchPreview()}>{text.linkGet}</HubButton>
      </>
    );
  } else if (step.kind === "loading") {
    body = <div {...scope("loading")}><HubLoading size="panel" label={text.linkLoading} step={text.linkLoading} /></div>;
  } else {
    const { preview } = step;
    body = (
      <>
        {source}
        <figure data-scope="webxdc-gate" data-part="self" aria-label={text.trustSelfLabel}
          className="hub-has-scope hub-scope-webxdc-gate hub-has-part hub-part-self"
        >
          <figcaption data-type="caption" data-scope="webxdc-gate" data-part="self-label"
            className="hub-has-scope hub-scope-webxdc-gate hub-has-part hub-part-self-label"
          >
            {text.trustSelfLabel}
          </figcaption>
          <div data-scope="webxdc-gate" data-part="app-head" className="hub-has-scope hub-scope-webxdc-gate hub-has-part hub-part-app-head">
            <WebxdcAppIcon />
            <span data-type="row-title" dir="auto">{preview.name}</span>
          </div>
          {preview.description !== null && <p data-type="body" dir="auto">{preview.description}</p>}
          {preview.author !== null && (
            <p data-type="caption" dir="auto">{`${text.trustAuthorLabel}: ${preview.author}`}</p>
          )}
        </figure>
        <dl data-scope="message-info" data-part="list" data-webxdc=""
          className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list"
        >
          {([
            ...(preview.version === null ? [] : [[text.linkVersionLabel, preview.version] as const]),
            [text.catalogSize, formatBytes(preview.size, localeTag, messages.common.units)] as const,
            [text.linkFingerprintLabel, preview.id] as const,
          ]).map(([label, value]) => (
            <div key={label} data-scope="message-info" data-part="row"
              className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row"
            >
              <dt>{label}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
        <p data-type="caption" {...scope("check")}>{preview.verified ? text.linkVerified : text.linkUnverified}</p>
      </>
    );
    footer = (
      <>
        <HubButton variant="secondary" disabled={busy} onClick={closeYappLinkAdd}>{messages.common.cancel}</HubButton>
        <HubButton variant="primary" state={busy ? "busy" : "idle"} busyLabel={text.linkLoading}
          onClick={() => void add(preview)}
        >
          {text.linkAdd}
        </HubButton>
      </>
    );
  }
  const feedback = error === null ? null : (
    <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
      className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
    >
      {error}
    </p>
  );
  return (
    <HubDialog open onClose={closeYappLinkAdd} size="sm" title={text.linkTitle} titleWrap
      closeLabel={messages.common.close} dismissLocked={busy} busy={busy} feedback={feedback} footer={footer}
    >
      <div {...scope("body")}>{body}</div>
    </HubDialog>
  );
}
