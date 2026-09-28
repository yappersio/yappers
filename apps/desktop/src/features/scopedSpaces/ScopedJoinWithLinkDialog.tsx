import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { formatShortCodeInput, isInlineCodeError } from "../shortCodes/shortCode";

import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

const DISPLAY_NAME_MAX = 200;

/**
 * "Join a Space" (design-system 10.7, md; plan slice FF1): a Space code or
 * an invite or join link (prefilled from deep links and direct-message
 * cards, never redeemed without the user's own Join) and an optional
 * display name for a code or link that needs approval. A code shows
 * uppercased and grouped as it is typed (`formatShortCodeInput`). A joined
 * Space opens with its portal's route; a request that waits for approval
 * turns the dialog into its pending state ("Request sent...") with Close.
 * An empty field and a code's own failures (malformed, not found, expired,
 * the registry unreachable, a friend code) sit in the field's own line,
 * every other error in the feedback slot.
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
  const start = formatShortCodeInput(prefill, "space");

  // Each opening starts from the prefill.
  useEffect(() => {
    if (!open) return;
    setLink(start);
    setDisplayName("");
    setLinkError(null);
    setPending(false);
  }, [open, start]);

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.joinWithLinkTitle}
      size="md"
      initialFocus={pending ? "close" : linkRef}
      dirty={!pending && (link !== start || displayName.length > 0)}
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
        if (result.outcome === "error") {
          if (!isInlineCodeError(result.errorCode)) {
            return { ok: false, message: text.errorMessage(result.errorCode) };
          }
          setLinkError(
            result.errorCode === "code_wrong_kind"
              ? messages.shortCodes.wrongKindInSpaceField
              : text.errorMessage(result.errorCode),
          );
          return;
        }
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
          <HubField
            label={messages.shortCodes.spaceFieldLabel}
            description={messages.shortCodes.spaceFieldHint}
            error={linkError}
            messageLines={2}
            required
          >
            <HubTextArea
              ref={linkRef}
              value={link}
              rowsMin={3}
              rowsMax={6}
              spellCheck={false}
              autoCapitalize="characters"
              onChange={(event) => {
                setLink(formatShortCodeInput(event.target.value, "space"));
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
