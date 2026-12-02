// Space settings > Save as template: reads this Space once, previews the
// parts the template can include, and writes a file or a yappers-template:
// link. Optional reads that fail are left out instead of blocking the rest.

import { Download, Link2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { saveSpaceTemplate } from "../../bridge/saveFilesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { writeClipboardText } from "../../shared/browser/writeClipboardText";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import {
  buildSpaceTemplate,
  loadSpaceTemplateSource,
  spaceTemplateSkippedChannels,
  TEMPLATE_EXPORT_DEFAULT_OPTIONS,
  type LoadedSpaceTemplateSource,
  type SpaceTemplateExportOptions,
} from "../spaceTemplates/exportSpaceTemplate";
import { serializeSpaceTemplate, spaceTemplateShareLink } from "../spaceTemplates/serializeSpaceTemplate";

/** One setting to include, drawn as the shared switch row. */
function IncludeRow({
  label,
  detail,
  checked,
  disabled,
  busy,
  onChange,
}: {
  label: string;
  detail: string;
  checked: boolean;
  disabled: boolean;
  busy: boolean;
  onChange(value: boolean): void;
}) {
  return (
    <HubSwitch
      checked={checked}
      disabled={disabled}
      busy={busy}
      label={label}
      description={detail}
      onCheckedChange={onChange}
    />
  );
}

export function SaveSpaceTemplateDialog({
  open,
  spaceId,
  spaceName,
  onClose,
  portal,
}: {
  open: boolean;
  spaceId: string;
  spaceName: string;
  onClose(): void;
  portal?: boolean;
}) {
  const { locale, messages } = useI18n();
  const text = messages.spaceTemplates;
  const [loaded, setLoaded] = useState<LoadedSpaceTemplateSource | null>(null);
  const [options, setOptions] = useState<SpaceTemplateExportOptions>(TEMPLATE_EXPORT_DEFAULT_OPTIONS);
  const [busy, setBusy] = useState(false);
  const [loadCode, setLoadCode] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return undefined;
    let live = true;
    setLoaded(null);
    setLoadCode(null);
    setOptions(TEMPLATE_EXPORT_DEFAULT_OPTIONS);
    void loadSpaceTemplateSource(spaceId, spaceName, locale).then(
      (value) => {
        if (!live) return;
        setLoaded(value);
        setOptions({
          roles: value.availability.roles,
          automod: value.availability.automod,
          joinGuard: value.availability.joinGuard,
          welcome: value.availability.welcome,
          onboarding: value.availability.onboarding,
          icon: value.availability.icon,
          suggestedBots: value.source.suggestedBots.length > 0,
        });
      },
      (error: unknown) => {
        if (live) setLoadCode(commandErrorCode(error));
      },
    );
    return () => {
      live = false;
    };
  }, [locale, open, spaceId, spaceName]);

  const plan = useMemo(
    () => (loaded === null ? null : buildSpaceTemplate(loaded.source, options)),
    [loaded, options],
  );
  const share = useMemo(
    () => (plan === null ? null : spaceTemplateShareLink(plan)),
    [plan],
  );
  const availability = loaded?.availability;
  const skipped = loaded === null ? null : spaceTemplateSkippedChannels(loaded.source, options);
  const bots = loaded?.source.suggestedBots ?? [];
  const channelCounts = plan === null
    ? { text: 0, voice: 0, forum: 0 }
    : {
        text: plan.channels.filter((channel) => channel.kind === "text").length,
        voice: plan.channels.filter((channel) => channel.kind === "voice").length,
        forum: plan.channels.filter((channel) => channel.kind === "forum").length,
      };

  async function saveFile() {
    if (plan === null || busy) return;
    setBusy(true);
    try {
      const saved = await saveSpaceTemplate(serializeSpaceTemplate(plan), text.templateName);
      if (saved !== null) toast.show({ tone: "positive", title: text.saved });
    } catch {
      toast.show({ tone: "danger", title: text.saveFailed });
    } finally {
      setBusy(false);
    }
  }

  async function copyLink() {
    if (plan === null || busy) return;
    setBusy(true);
    try {
      if (share === null || !share.ok) return;
      if (await writeClipboardText(share.link)) toast.show({ tone: "positive", title: text.copied });
      else toast.show({ tone: "danger", title: text.copyFailed });
    } catch {
      toast.show({ tone: "danger", title: text.copyFailed });
    } finally {
      setBusy(false);
    }
  }

  return (
    <HubDialog
      open={open}
      onClose={() => {
        if (!busy) onClose();
      }}
      title={text.saveTitle}
      closeLabel={messages.common.close}
      size="lg"
      busy={busy}
      dismissLocked={busy}
      portal={portal}
      footer={
        <>
          <HubButton type="button" variant="secondary" disabled={busy || plan === null} onClick={() => void saveFile()}>
            <Download aria-hidden="true" size={14} />
            {text.saveFile}
          </HubButton>
          <HubButton
            type="button"
            variant="primary"
            disabled={busy || plan === null || share === null || !share.ok}
            onClick={() => void copyLink()}
          >
            <Link2 aria-hidden="true" size={14} />
            {text.copyLink}
          </HubButton>
        </>
      }
    >
      {loadCode !== null && (
        <p role="alert" data-type="caption" className="hub-space-template-note">
          {text.readFailed}
        </p>
      )}
      {loaded === null && loadCode === null && <HubSkeleton shape="line" width="long" />}
      {plan !== null && availability !== undefined && (
        <div data-scope="space-template" data-part="save" className="hub-space-template-save">
          <section data-scope="space-template" data-part="counts" className="hub-space-template-counts">
            <h3 data-type="row-title">{text.previewTitle}</h3>
            <p data-type="caption">
              {text.countChannels(plan.channels.length)} · {text.countCategories(plan.categories.length)} ·{" "}
              {text.countRoles(plan.roles.length)}
            </p>
            <p data-type="caption">{text.channelKinds(channelCounts.text, channelCounts.voice, channelCounts.forum)}</p>
            {skipped !== null && skipped.appRooms > 0 && (
              <p data-type="caption">{text.appRoomsNotIncluded(skipped.appRooms)}</p>
            )}
            {skipped !== null && skipped.privateRooms > 0 && (
              <p data-type="caption">{text.privateRoomsNotIncluded(skipped.privateRooms)}</p>
            )}
            {share !== null && !share.ok && (
              <p data-type="caption">{text.linkTooBig}</p>
            )}
          </section>
          <div data-scope="space-template" data-part="switches" className="hub-space-template-switches">
            <IncludeRow
              label={text.roles}
              detail={text.countRoles(plan.roles.length)}
              checked={options.roles}
              disabled={!availability.roles}
              busy={busy}
              onChange={(roles) => setOptions((current) => ({ ...current, roles }))}
            />
            <IncludeRow
              label={text.automodHeading}
              detail={plan.automod === null ? text.automodOff : text.included}
              checked={options.automod}
              disabled={!availability.automod}
              busy={busy}
              onChange={(automod) => setOptions((current) => ({ ...current, automod }))}
            />
            <IncludeRow
              label={text.joinGuardOn}
              detail={plan.joinGuard === null ? text.joinGuardOff : text.included}
              checked={options.joinGuard}
              disabled={!availability.joinGuard}
              busy={busy}
              onChange={(joinGuard) => setOptions((current) => ({ ...current, joinGuard }))}
            />
            <IncludeRow
              label={text.welcomeOn}
              detail={plan.welcome === null ? text.welcomeOff : text.welcomeOn}
              checked={options.welcome}
              disabled={!availability.welcome}
              busy={busy}
              onChange={(welcome) => setOptions((current) => ({ ...current, welcome }))}
            />
            <IncludeRow
              label={text.onboardingHeading}
              detail={plan.onboarding === null ? text.onboardingOff : text.included}
              checked={options.onboarding}
              disabled={!availability.onboarding}
              busy={busy}
              onChange={(onboarding) => setOptions((current) => ({ ...current, onboarding }))}
            />
            <IncludeRow
              label={text.iconOn}
              detail={plan.icon === null ? text.iconOff : text.included}
              checked={options.icon}
              disabled={!availability.icon}
              busy={busy}
              onChange={(icon) => setOptions((current) => ({ ...current, icon }))}
            />
            <IncludeRow
              label={text.suggestedBots}
              detail={bots.length === 0 ? text.unavailable : text.countBots(bots.length)}
              checked={options.suggestedBots}
              disabled={bots.length === 0}
              busy={busy}
              onChange={(suggestedBots) => setOptions((current) => ({ ...current, suggestedBots }))}
            />
          </div>
        </div>
      )}
    </HubDialog>
  );
}
