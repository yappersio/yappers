import { useEffect } from "react";

import { CloseIcon } from "../../shared/ui/icons/HubIcons";

import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { linkPolicyStore, useTrustedHosts } from "../messageBody/linkPolicyStore";
import {
  linkPreviewsStore,
  useLinkPreviewsSetting,
} from "../messageBody/linkPreviewsSettingsStore";
import { SettingsGroup } from "./SettingsPage";

export interface LinkPreviewsViewProps {
  previews: boolean;
  /** True in Private mode: the host answers `allowed: false` and builds no preview. */
  unavailable?: boolean;
  loading?: boolean;
  error?: string | null;
  /** The sites whose links open without asking, in the order they were trusted. */
  trusted: readonly string[];
  onPreviewsChange(next: boolean): void;
  onUntrust(host: string): void;
  onRetry?(): void;
}

/** The group as it draws one state. */
export function LinkPreviewsView({
  previews,
  unavailable = false,
  loading = false,
  error = null,
  trusted,
  onPreviewsChange,
  onUntrust,
  onRetry,
}: LinkPreviewsViewProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.settings;
  return (
    <SettingsGroup title={text.groupTitle} description={text.groupDescription}>
      <HubSwitch
        checked={previews}
        label={text.previews}
        description={text.previewsDescription}
        disabled={loading}
        onCheckedChange={onPreviewsChange}
      />
      {unavailable && (
        <p data-scope="link-trust" data-part="note" data-type="caption" role="status"
          className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-note"
        >
          {text.previewsPrivate}
        </p>
      )}
      {error !== null && (
        <p data-scope="link-trust" data-part="note" data-type="caption" role="status"
          className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-note"
        >
          {text.previewsUnavailable}
          {onRetry !== undefined && (
            <HubButton variant="secondary" size="sm" onClick={onRetry}>
              {messages.common.retry}
            </HubButton>
          )}
        </p>
      )}
      <div data-scope="link-trust" data-part="root"
        className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-root"
      >
        <p data-scope="link-trust" data-part="title" data-type="row-title"
          className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-title"
        >
          {text.trustedTitle}
        </p>
        <p data-scope="link-trust" data-part="description" data-type="caption"
          className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-description"
        >
          {trusted.length === 0 ? text.trustedEmpty : text.trustedDescription}
        </p>
        {trusted.length > 0 && (
          <ul data-scope="link-trust" data-part="list" aria-label={text.trustedTitle}
            className="hub-has-scope hub-scope-link-trust hub-has-part hub-part-list"
          >
            {trusted.map((host) => (
              <HubListRow
                key={host}
                as="li"
                label={<span dir="ltr">{host}</span>}
                end={
                  <HubIconButton
                    label={text.untrust(host)}
                    size="sm"
                    icon={<CloseIcon aria-hidden="true" />}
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
 * T16/T64). The switch asks the host (`link_previews_get` / `link_previews_set`, M10) whether the
 * links the reader sends get a preview (built through the Yappers servers, never by the reader's
 * device dialing the site) and whether the previews others embed show. Private mode answers
 * `allowed: false`: no preview is built, which the note says, while the switch still governs the
 * previews others sent. The list is the sites this account trusted when a link asked to open
 * (`linkPolicyStore.ts`): their links open without the question, and Remove takes the trust back
 * at once, so the next link asks again.
 */
export function SettingsLinkPreviewsGroup({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.messageBody.settings;
  const confirm = useConfirm();
  const previews = useLinkPreviewsSetting();
  const { settings: privacy } = useConnectionPrivacy();
  const trusted = useTrustedHosts(accountId);
  useEffect(() => { void linkPreviewsStore.getState().load(); }, []);
  return (
    <LinkPreviewsView
      previews={previews.setting?.previews ?? false}
      unavailable={privacy?.connectionPrivacy === "private"}
      loading={previews.loading || previews.setting === null}
      error={previews.error}
      trusted={trusted}
      onPreviewsChange={(next) => {
        void linkPreviewsStore.getState().setEnabled(next).catch((error: unknown) => {
          toast.show({ tone: "danger", title: text.previewsSaveFailed(commandErrorCode(error)) });
        });
      }}
      onRetry={() => void linkPreviewsStore.getState().load()}
      onUntrust={(host) => {
        void confirm({
          title: text.untrustConfirmTitle(host),
          description: text.untrustConfirmDescription,
          confirmLabel: text.untrustConfirmAction,
          tone: "danger",
          action: async () => {
            linkPolicyStore.getState().untrustHost(accountId, host);
            return { ok: true };
          },
          target: {
            key: `untrust:${accountId}:${host}`,
            isCurrent: () => {
              const state = canonicalStore.getState().loadState;
              return state.kind === "ready" && state.snapshot.account.state === "ready" &&
                state.snapshot.account.accountId === accountId &&
                linkPolicyStore.getState().policy.trusted[accountId]?.includes(host) === true;
            },
          },
        });
      }}
    />
  );
}
