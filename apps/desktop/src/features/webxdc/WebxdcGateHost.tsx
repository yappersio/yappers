// The mini app safety gate's dialogs (2026-11-23): the one-time introduction a new account reads
// on this device, the trust card each new bundle hash gets before its app loads, the storage card
// for a raised declared quota, and (2026-11-29) the question about each permission the Yapp
// declares and was never asked about here. All sit on
// the one open path (`requestWebxdcOpen`); Cancel closes without opening anything.

import { BellRing, TriangleAlert } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import {
  webxdcManifest,
  webxdcPermissions,
  type WebxdcManifest,
  type YappPermissions,
} from "../../bridge/webxdcBridge";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import { shownYappName } from "./yappName";
import { webxdcPhraseMatches } from "./webxdcGate";
import {
  acceptWebxdcQuota,
  answerWebxdcPermissions,
  cancelWebxdcGate,
  confirmWebxdcIntro,
  trustWebxdcApp,
  useWebxdcStore,
} from "./webxdcStore";

function scope(part: string) {
  return {
    "data-scope": "webxdc-gate",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-gate hub-has-part hub-part-${part}`,
  } as const;
}

function Fact({ label, children }: { label: string; children: string }) {
  return (
    <div data-scope="message-info" data-part="row" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

function Actions({ children }: { children: ReactNode }) {
  return <div {...scope("actions")}>{children}</div>;
}

export function WebxdcGateHost() {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const gate = useWebxdcStore((state) => state.gate);
  const [typed, setTyped] = useState("");
  const [manifest, setManifest] = useState<WebxdcManifest | null>(null);
  const [permissions, setPermissions] = useState<YappPermissions | null>(null);

  // A new question starts with an empty field; an answered one takes its word away.
  useEffect(() => {
    setTyped("");
  }, [gate?.request.instance.instance, gate?.step]);

  // The trust card describes the exact bundle this device would run. A bundle
  // that cannot be read yet simply shows the card without the self-description.
  const gateInstance = gate?.request.instance.instance;
  const gateBundleHash = gate?.request.instance.bundleHash;
  useEffect(() => {
    setManifest(null);
    setPermissions(null);
    if (gate?.step !== "trust" || gateInstance === undefined || gateBundleHash === undefined) {
      return undefined;
    }
    let live = true;
    void webxdcManifest(gateInstance, gateBundleHash)
      .then((next) => {
        if (live) setManifest(next);
      })
      .catch(() => undefined);
    void webxdcPermissions(gateBundleHash)
      .then((next) => {
        if (live) setPermissions(next);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [gate?.step, gateBundleHash, gateInstance]);

  if (gate === null) return null;

  if (gate.step === "intro") {
    const ready = webxdcPhraseMatches(typed, text.introWord, locale);
    const submit = () => {
      if (ready) confirmWebxdcIntro();
    };
    return (
      <HubDialog open onClose={cancelWebxdcGate} size="sm" title={text.introTitle} titleWrap
        closeLabel={messages.common.close}
        footer={
          <Actions>
            <HubButton variant="secondary" onClick={cancelWebxdcGate}>{messages.common.cancel}</HubButton>
            <HubButton variant="primary" disabled={!ready} onClick={submit}>{text.introConfirm}</HubButton>
          </Actions>
        }
      >
        <div {...scope("intro")}>
          <p data-type="body">{text.introMadeBy}</p>
          <HubCallout tone="warning" icon={<TriangleAlert aria-hidden="true" size={16} />} title={text.introNeverTitle}>
            {text.introNever}
          </HubCallout>
          <p data-type="body">{text.introSealed}</p>
          <HubField label={text.introTypeLabel} messageLines={1}>
            <HubTextField
              value={typed}
              autoComplete="off"
              onChange={(event) => setTyped(event.target.value)}
              onKeyDown={(event) => {
                if (isImeKey(event.nativeEvent)) return;
                if (event.key === "Enter") submit();
              }}
            />
          </HubField>
        </div>
      </HubDialog>
    );
  }

  if (gate.step === "permission") {
    const name = webxdcDisplayName(gate.request.instance);
    return (
      <HubDialog open onClose={cancelWebxdcGate} size="sm" title={text.permissionTitle} titleWrap
        closeLabel={messages.common.close}
        footer={
          <Actions>
            <HubButton variant="secondary" onClick={() => void answerWebxdcPermissions(false)}>{text.permissionDeny}</HubButton>
            <HubButton variant="primary" onClick={() => void answerWebxdcPermissions(true)}>{text.permissionAllow}</HubButton>
          </Actions>
        }
      >
        <div {...scope("permission")}>
          <div {...scope("app-head")}>
            <WebxdcAppIcon />
            <span data-type="row-title" dir="auto" {...scope("app-name")}>{name}</span>
          </div>
          <HubCallout tone="info" icon={<BellRing aria-hidden="true" size={16} />}>
            {text.permissionText(name)}
          </HubCallout>
        </div>
      </HubDialog>
    );
  }

  const request = gate.request;
  if (gate.step === "storage") {
    const quota = gate.quota;
    if (quota === undefined) return null;
    const now = formatBytes(quota.nowBytes, localeTag, messages.common.units);
    const previous = formatBytes(quota.previousBytes, localeTag, messages.common.units);
    return (
      <HubDialog open onClose={cancelWebxdcGate} size="sm" title={text.storageQuotaTitle} titleWrap
        closeLabel={messages.common.close}
        footer={
          <Actions>
            <HubButton variant="secondary" onClick={cancelWebxdcGate}>{messages.common.cancel}</HubButton>
            <HubButton variant="primary" onClick={acceptWebxdcQuota}>{text.storageQuotaOpen}</HubButton>
          </Actions>
        }
      >
        <div {...scope("storage")}>
          <p data-type="body">{text.storageQuotaBody(now)}</p>
          <HubCallout tone="info">{text.storageQuotaChanges}</HubCallout>
          {quota.previousBytes > 0 && (
            <p data-type="caption">{text.storageQuotaPrevious(previous, now)}</p>
          )}
        </div>
      </HubDialog>
    );
  }
  const baseLanguage = locale.split("-")[0]!;
  const localized = manifest?.l10n[locale] ?? manifest?.l10n[baseLanguage] ?? null;
  // A name posing as the product shows as the neutral one (`yappName.ts`).
  const name = shownYappName(localized?.name
    ?? (request.instance.manifestName.trim() || request.instance.bundleFileName));
  const description = localized?.description ?? manifest?.description ?? null;
  const place = request.chat.kind === "dm" ? text.trustDirect : request.chat.name;
  const size = formatBytes(request.instance.bundleBytes, localeTag, messages.common.units);
  return (
    <HubDialog open onClose={cancelWebxdcGate} size="sm" title={text.trustTitle} titleWrap
      closeLabel={messages.common.close}
      footer={
        <Actions>
          <HubButton variant="secondary" onClick={cancelWebxdcGate}>{messages.common.cancel}</HubButton>
          <HubButton variant="primary" onClick={() => trustWebxdcApp(manifest?.storageQuotaBytes ?? null)}>{text.trustOpen}</HubButton>
        </Actions>
      }
    >
      <div {...scope("trust")}>
        {/* MEDIUM-3: every string the Yapp wrote about itself (its name, description, author and
            website) stands in one attributed block, set apart from the host's own copy, so a
            Yapp can never speak in the host's voice ("Verified by Yappers"). */}
        <figure {...scope("self")} aria-label={text.trustSelfLabel}>
          <figcaption data-type="caption" {...scope("self-label")}>{text.trustSelfLabel}</figcaption>
          <div {...scope("app-head")}>
            <WebxdcAppIcon />
            <span data-type="row-title" dir="auto" {...scope("app-name")}>{name}</span>
          </div>
          {description !== null && (
            <p data-type="body" dir="auto" {...scope("trust-description")}>{description}</p>
          )}
          {manifest?.author !== null && manifest?.author !== undefined && (
            <p data-type="caption" dir="auto" {...scope("self-fact")}>
              {`${text.trustAuthorLabel}: ${manifest.author}`}
            </p>
          )}
          {manifest?.homepage !== null && manifest?.homepage !== undefined && (
            <p data-type="caption" dir="ltr" {...scope("self-fact")}>
              {`${text.trustHomepageLabel}: ${manifest.homepage}`}
            </p>
          )}
        </figure>
        {gate.official && <HubBadge kind="label" tone="positive" size="xs" value={text.trustOfficial} />}
        {manifest !== null && manifest.categories.length > 0 && (
          <div {...scope("categories")}>
            {manifest.categories.map((category) => (
              <HubBadge key={category} kind="label" tone="neutral" size="xs"
                value={text.categories[category as keyof typeof text.categories]}
              />
            ))}
          </div>
        )}
        <dl data-scope="message-info" data-part="list" data-webxdc=""
          className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list"
        >
          <Fact label={text.trustFromLabel}>{`${request.senderName} · ${place}`}</Fact>
          <Fact label={text.trustSizeLabel}>{size}</Fact>
          <Fact label={text.trustCanLabel}>{text.trustCan}</Fact>
          {/* The file may still be on another device. Show the notice before accepting an unread bundle too. */}
          {manifest?.linkVideo !== false && <Fact label={text.trustAsksLabel}>{text.videoNotice}</Fact>}
          {manifest !== null && manifest.permissions.includes("notifications") && (
            <Fact label={text.trustAsksLabel}>
              {permissions?.notifications === "off"
                ? `${text.permissionNotifications} · ${text.permissionBlocked}`
                : text.permissionNotifications}
            </Fact>
          )}
        </dl>
        {gate.changed && <HubCallout tone="warning">{text.trustChanged}</HubCallout>}
      </div>
    </HubDialog>
  );
}
