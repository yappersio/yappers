import { useEffect, useState } from "react";

import { spaceJoinLinkCode } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { FullLinkDisclosure } from "../people/PermanentFriendCodeQr";
import { spaceShareLinkFor } from "../shortCodes/shortCode";

/**
 * The text a join link is shared by (pure use of the bridge): its `yapp.contact` link, built from
 * the one-line code, or from the long link when the code cannot be made (no network yet): the long
 * link always works without a lookup.
 */
export async function joinLinkShareText(
  spaceId: string,
  linkOperationId: string,
  longLink: () => Promise<string | null>,
): Promise<string | null> {
  try {
    return spaceShareLinkFor((await spaceJoinLinkCode(spaceId, linkOperationId)).code);
  } catch {
    const long = await longLink();
    return long === null ? null : spaceShareLinkFor(long);
  }
}

type CodeState = { phase: "loading" } | { phase: "ready"; code: string } | { phase: "failed" };

/**
 * A made join link as people share it (Space admin's Join link, the group invite link): its
 * `yapp.contact` link to copy, the long link behind a collapsed Full link. When the code cannot be
 * made, the long link stands in its place.
 */
export function JoinLinkCodeField({
  spaceId,
  linkOperationId,
  linkText,
  label,
  copyLabel,
  copiedLabel,
  failedLabel,
}: {
  spaceId: string;
  linkOperationId: string;
  linkText: string;
  label: string;
  copyLabel: string;
  copiedLabel: string;
  failedLabel: string;
}) {
  const { messages } = useI18n();
  const [state, setState] = useState<CodeState>({ phase: "loading" });
  const [fullOpen, setFullOpen] = useState(false);
  useEffect(() => {
    let current = true;
    setState({ phase: "loading" });
    spaceJoinLinkCode(spaceId, linkOperationId).then(
      (code) => {
        if (current) setState({ phase: "ready", code: code.code });
      },
      () => {
        if (current) setState({ phase: "failed" });
      },
    );
    return () => {
      current = false;
    };
  }, [spaceId, linkOperationId]);

  if (state.phase === "loading") return <HubSkeleton shape="rect" />;
  const value = spaceShareLinkFor(state.phase === "ready" ? state.code : linkText);
  return (
    <>
      <HubCopyField
        value={value}
        label={label}
        copyLabel={copyLabel}
        copiedLabel={copiedLabel}
        failedLabel={failedLabel}
        format="middle"
      />
      {state.phase === "ready" && (
        <FullLinkDisclosure open={fullOpen} onOpenChange={setFullOpen} value={linkText}
          label={messages.inviteFlow.share.linkLabel} />
      )}
    </>
  );
}
