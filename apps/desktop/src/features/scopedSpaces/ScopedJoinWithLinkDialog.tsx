import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

const DISPLAY_NAME_MAX = 200;

/**
 * "Join with a link" (design-system 10.7, md): an invite or join link
 * (prefilled from deep links and direct-message cards, never redeemed
 * without the user's own Join) and an optional display name for a link
 * that needs approval. A joined Space opens with its portal's route; a
 * request that waits for approval turns the dialog into its pending state
 * ("Request sent...") with Close. Errors sit in the feedback slot; an
 * empty link is refused in the field's own line.
 */
export function ScopedJoinWithLinkDialog({
  accountId,
  open,
  prefill,
  onClose,
}: {
  accountId: string;
  open: boolean;
  /** A link to start from (a deep link or a direct-message card). */
  prefill: string;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  const [link, setLink] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [linkError, setLinkError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const linkRef = useRef<HTMLTextAreaElement>(null);

  // Each opening starts from the prefill.
  useEffect(() => {
    if (!open) return;
    setLink(prefill);
    setDisplayName("");
    setLinkError(null);
    setPending(false);
  }, [open, prefill]);

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.joinWithLinkTitle}
      size="md"
      initialFocus={pending ? "close" : linkRef}
      dirty={!pending && (link !== prefill || displayName.length > 0)}
      submitLabel={text.join}
      submitDisabled={pending}
      cancelLabel={pending ? text.close : undefined}
      feedback={null}
      onSubmit={async () => {
        const trimmed = link.trim();
        if (trimmed.length === 0) {
          setLinkError(text.joinLinkRequired);
          return;
        }
        setLinkError(null);
        const name = displayName.trim();
        const result = await redeemScopedLinkAction(scopedSpaceQueryStore, trimmed, name.length > 0 ? name : null);
        if (result.outcome === "error") return { ok: false, message: text.errorMessage(result.errorCode) };
        if (result.outcome === "requestPending") {
          setPending(true);
          return { ok: true };
        }
        onClose();
        void navigate(buildSpaceRoute(result.spaceId), { state: productLocationState(accountId) });
        return { ok: true };
      }}
    >
      {pending ? (
        <p data-scope="space-join" data-part="pending" data-type="body" role="status">
          {text.joinRequestPending}
        </p>
      ) : (
        <div data-scope="space-join" data-part="fields">
          <HubField label={text.joinLinkLabel} error={linkError} messageLines={2} required>
            <HubTextArea
              ref={linkRef}
              value={link}
              rowsMin={3}
              rowsMax={6}
              spellCheck={false}
              onChange={(event) => {
                setLink(event.target.value);
                if (linkError !== null) setLinkError(null);
              }}
            />
          </HubField>
          <HubField
            label={text.joinDisplayNameLabel}
            description={text.joinDisplayNameHint}
            optionalLabel={text.optional}
          >
            <HubTextField
              value={displayName}
              maxLength={DISPLAY_NAME_MAX}
              onChange={(event) => setDisplayName(event.target.value)}
            />
          </HubField>
        </div>
      )}
    </HubFormDialog>
  );
}
