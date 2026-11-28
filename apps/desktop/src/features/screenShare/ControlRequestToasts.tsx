// The sharer's control requests (`controlStore.ts`): each viewer's request to control this
// device's screen is a toast naming the verified person, with Allow; closing it declines. Allow
// opens the control dialog, which says plainly what a grant means, offers the glow setting and the
// per-grant system-shortcut opt-in, and only then grants. Ignored, the request expires with the
// host's 30 s. Mounted once by the shell, so a request outlives any panel. Renders nothing itself.

import { BadgeCheck } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { answerControlRequest } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { accountFingerprint } from "../../shared/format/accountFingerprint";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { knownContactProfile } from "../people/knownContactProfiles";
import { useKnownMemberNames } from "../people/personName";

import { glowStore, useControlGlow, useSharerControls } from "./controlStore";
import { peerKey } from "./streamersStore";

/** A request waits this long on the host before it expires. */
const REQUEST_MS = 30_000;

interface Asking {
  peer: { accountId: string; deviceId: string };
  name: string;
}

export function ControlRequestToasts() {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const controls = useSharerControls();
  const glow = useControlGlow();
  const names = useKnownMemberNames();
  const friendIds = useCanonicalStore((state) => {
    if (state.loadState.kind !== "ready") return "";
    const account = state.loadState.snapshot.account;
    if (account.state !== "ready") return "";
    return account.contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => contact.accountId)
      .join("|");
  });
  const [asking, setAsking] = useState<Asking | null>(null);
  const [allowShortcuts, setAllowShortcuts] = useState(false);
  const shown = useRef(new Map<string, ToastId>());
  const nameOf = (accountId: string): string =>
    names.get(accountId)
    ?? (knownContactProfile(accountId)?.displayName.trim()
      || messages.people.unnamedPerson(accountId.slice(0, 4).toUpperCase()));
  const nameRef = useRef(nameOf);
  nameRef.current = nameOf;
  const isContact = (accountId: string): boolean =>
    friendIds.split("|").includes(accountId);
  // Never the display name alone: whether this is a contact and the short
  // account code travel together, and the verified mark is drawn beside it.
  const identityOf = (accountId: string): string => {
    const status = isContact(accountId)
      ? `✓ ${text.controlContact}`
      : text.controlNotContact;
    return `${status} · ${text.controlAccountCode(accountFingerprint(accountId))}`;
  };
  const identityRef = useRef(identityOf);
  identityRef.current = identityOf;

  useEffect(() => {
    const waiting = new Set(controls.requests.map(peerKey));
    for (const [key, id] of shown.current) {
      if (waiting.has(key)) continue;
      toast.dismiss(id);
      shown.current.delete(key);
    }
    for (const peer of controls.requests) {
      const key = peerKey(peer);
      if (shown.current.has(key)) continue;
      let answered = false;
      const decline = () => {
        if (answered) return;
        answered = true;
        void answerControlRequest(peer, false, false).catch(() => undefined);
      };
      const id = toast.show({
        tone: "warning",
        title: text.controlRequestTitle(nameRef.current(peer.accountId)),
        description: `${text.controlRequestBody} ${identityRef.current(peer.accountId)}`,
        duration: REQUEST_MS,
        owner: "screen-share-control",
        action: {
          label: text.controlAllow,
          onAction: () => {
            if (answered) return;
            answered = true;
            setAllowShortcuts(false);
            setAsking({ peer, name: nameRef.current(peer.accountId) });
            toast.dismiss(id);
          },
        },
        closeLabel: text.controlDecline,
        onClose: decline,
        onDismiss: () => {
          shown.current.delete(key);
        },
      });
      shown.current.set(key, id);
    }
  }, [controls.requests, text]);

  useEffect(() => () => {
    for (const id of shown.current.values()) toast.dismiss(id);
    shown.current.clear();
  }, []);

  // The request went away (the viewer left, the share ended, it expired): the dialog closes
  // without an answer, as an ignored request does.
  useEffect(() => {
    if (asking === null) return;
    if (controls.requests.some((peer) => peerKey(peer) === peerKey(asking.peer))) return;
    setAsking(null);
  }, [asking, controls.requests]);

  if (asking === null) return null;
  const answer = (allow: boolean) => {
    void answerControlRequest(asking.peer, allow, allowShortcuts).catch(() => undefined);
    setAsking(null);
  };
  return (
    <ControlGrantDialogView
      name={asking.name}
      accountId={asking.peer.accountId}
      contact={isContact(asking.peer.accountId)}
      glow={glow}
      allowShortcuts={allowShortcuts}
      availability={controls.availability}
      onGlow={glowStore.set}
      onAllowShortcuts={setAllowShortcuts}
      onDecline={() => answer(false)}
      onAllow={() => answer(true)}
    />
  );
}

/** The grant dialog itself, presentational so a markup test renders it without the host. */
export function ControlGrantDialogView({
  name,
  accountId,
  contact,
  glow,
  allowShortcuts,
  availability = "ready",
  onGlow,
  onAllowShortcuts,
  onDecline,
  onAllow,
  inline = false,
}: {
  name: string;
  accountId?: string;
  /** Whether the requester is an accepted contact, shown with a verified mark. */
  contact?: boolean;
  glow: boolean;
  allowShortcuts: boolean;
  availability?:
    | "ready"
    | "accessibility"
    | "wayland"
    | "unverified"
    | "elevated"
    | "unsupported";
  onGlow(on: boolean): void;
  onAllowShortcuts(on: boolean): void;
  onDecline(): void;
  onAllow(): void;
  /** Render in place, for a markup test; the app portals it above the page. */
  inline?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  return (
    <HubDialog
      open
      onClose={onDecline}
      title={text.controlRequestTitle(name)}
      description={text.controlRequestBody}
      role="alertdialog"
      closeLabel={text.controlDecline}
      portal={!inline}
      footer={
        <>
          <HubButton variant="ghost" onClick={onDecline}>{text.controlDecline}</HubButton>
          <HubButton variant="danger" disabled={availability !== "ready"} onClick={onAllow}>
            {text.controlAllow}
          </HubButton>
        </>
      }
    >
      <p data-part="control-warning">{text.controlRequestBody}</p>
      <p data-part="control-identity">
        {contact === true && <BadgeCheck size={16} aria-hidden="true" />}
        {contact === true ? text.controlContact : text.controlNotContact}
        {accountId !== undefined && (
          <code> · {text.controlAccountCode(accountFingerprint(accountId))}</code>
        )}
      </p>
      <p data-part="control-note">{text.controlCtrlAltDel}</p>
      {availability === "accessibility" && (
        <p data-part="control-accessibility" role="alert">{text.controlAccessibility}</p>
      )}
      {availability === "wayland" && (
        <p data-part="control-wayland" role="alert">{text.controlWayland}</p>
      )}
      {availability === "elevated" && (
        <p data-part="control-elevated" role="alert">{text.controlElevated}</p>
      )}
      {availability === "unverified" && (
        <p data-part="control-unverified" role="alert">{text.controlUnverified}</p>
      )}
      <HubSwitch
        checked={glow}
        label={text.controlGlow}
        description={text.controlGlowHint}
        onCheckedChange={onGlow}
      />
      <HubSwitch
        checked={allowShortcuts}
        label={text.controlAllowShortcuts}
        description={text.controlAllowShortcutsHint}
        onCheckedChange={onAllowShortcuts}
      />
    </HubDialog>
  );
}
