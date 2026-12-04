import { useCallback, useEffect, useState } from "react";

import { spaceJoinLinkCode, type SpaceCodeLifetime, type SpaceShortCode } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { FullLinkDisclosure } from "../people/PermanentFriendCodeQr";
import { spaceShareLinkFor } from "../shortCodes/shortCode";

import { SpaceCodeForms, sharedCodeText } from "./SpaceCodeForms";

/**
 * The text a join link is shared by (pure use of the bridge): its `yapp.contact` link, built from
 * the short code while one lives, else the one-line code, or from the long link when the code
 * cannot be made (no network yet): the long link always works without a lookup.
 */
export async function joinLinkShareText(
  spaceId: string,
  linkOperationId: string,
  longLink: () => Promise<string | null>,
): Promise<string | null> {
  try {
    return spaceShareLinkFor(sharedCodeText(await spaceJoinLinkCode(spaceId, linkOperationId)));
  } catch {
    const long = await longLink();
    return long === null ? null : spaceShareLinkFor(long);
  }
}

type CodeState = { phase: "loading" } | { phase: "ready"; code: SpaceShortCode } | { phase: "failed" };

/**
 * A made join link as people share it (Space admin's Join link, the group invite link): its
 * `yapp.contact` link to copy (by the short code while one lives), then the short code and the
 * `YAPPERS:` code, each copyable, the short code's lifetime and Rotate code (`SpaceCodeForms`), and
 * the long link behind a collapsed Full link. A new short code lives `shortLifetime` (null: as the
 * last one did, else a week). When the code cannot be made, the long link stands in its place.
 */
export function JoinLinkCodeField({
  spaceId,
  linkOperationId,
  linkText,
  label,
  copyLabel,
  copiedLabel,
  failedLabel,
  shortLifetime = null,
  approval = null,
}: {
  spaceId: string;
  linkOperationId: string;
  linkText: string;
  label: string;
  copyLabel: string;
  copiedLabel: string;
  failedLabel: string;
  shortLifetime?: SpaceCodeLifetime | null;
  /** Whether joining by the link needs approval; null when it is not known here. */
  approval?: boolean | null;
}) {
  const { messages } = useI18n();
  const [state, setState] = useState<CodeState>({ phase: "loading" });
  const [fullOpen, setFullOpen] = useState(false);
  useEffect(() => {
    let current = true;
    setState({ phase: "loading" });
    spaceJoinLinkCode(spaceId, linkOperationId, shortLifetime).then(
      (code) => {
        if (current) setState({ phase: "ready", code });
      },
      () => {
        if (current) setState({ phase: "failed" });
      },
    );
    return () => {
      current = false;
    };
  }, [spaceId, linkOperationId, shortLifetime]);
  const onChanged = useCallback((next: SpaceShortCode) => {
    setState((current) =>
      current.phase === "ready" && current.code.code === next.code ? { phase: "ready", code: next } : current,
    );
  }, []);

  if (state.phase === "loading") return <HubSkeleton shape="rect" />;
  const value = spaceShareLinkFor(state.phase === "ready" ? sharedCodeText(state.code) : linkText);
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
        <>
          <SpaceCodeForms code={state.code} approval={approval} showLink={false} onChanged={onChanged} />
          <FullLinkDisclosure open={fullOpen} onOpenChange={setFullOpen} value={linkText}
            label={messages.inviteFlow.share.linkLabel} />
        </>
      )}
    </>
  );
}
