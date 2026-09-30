import { X } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import {
  linkPolicyStore,
  usePreviewsEnabled,
  useTrustedHosts,
} from "../messageBody/linkPolicyStore";
import { SettingsGroup } from "./SettingsPage";

export interface LinkPreviewsViewProps {
  previews: boolean;
  /** The sites whose links open without asking, in the order they were trusted. */
  trusted: readonly string[];
  onPreviewsChange(next: boolean): void;
  onUntrust(host: string): void;
}

/** The group as it draws one state. */
export function LinkPreviewsView({
  previews,
  trusted,
  onPreviewsChange,
  onUntrust,
}: LinkPreviewsViewProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.settings;
  return (
    <SettingsGroup title={text.groupTitle} description={text.groupDescription}>
      <HubSwitch
        checked={previews}
        label={text.previews}
        description={text.previewsDescription}
        onCheckedChange={onPreviewsChange}
      />
      <div data-scope="link-trust" data-part="root">
        <p data-scope="link-trust" data-part="title" data-type="body">
          {text.trustedTitle}
        </p>
        <p data-scope="link-trust" data-part="description" data-type="caption">
          {trusted.length === 0 ? text.trustedEmpty : text.trustedDescription}
        </p>
        {trusted.length > 0 && (
          <ul data-scope="link-trust" data-part="list" aria-label={text.trustedTitle}>
            {trusted.map((host) => (
              <HubListRow
                key={host}
                as="li"
                label={<span dir="ltr">{host}</span>}
                end={
                  <HubIconButton
                    label={text.untrust(host)}
                    size="sm"
                    icon={<X aria-hidden="true" />}
                    onClick={() => onUntrust(host)}
                  />
                }
              />
            ))}
          </ul>
        )}
      </div>
    </SettingsGroup>
  );
}

/**
 * What a message's links can do, the third group of Settings > Privacy (test round 1, T6 and
 * T16). The switch turns link previews (images, videos and Space invitations under a message)
 * on and off for this device; it says what loading one tells the other side. The list is the
 * sites this account trusted when a link asked to open (`linkPolicyStore.ts`): their links open
 * without the question, and Remove takes the trust back at once, so the next link asks again.
 * Both are kept on this device, and a change takes effect at once.
 */
export function SettingsLinkPreviewsGroup({ accountId }: { accountId: string }) {
  const previews = usePreviewsEnabled();
  const trusted = useTrustedHosts(accountId);
  return (
    <LinkPreviewsView
      previews={previews}
      trusted={trusted}
      onPreviewsChange={(next) => linkPolicyStore.getState().setPreviews(next)}
      onUntrust={(host) => linkPolicyStore.getState().untrustHost(accountId, host)}
    />
  );
}
