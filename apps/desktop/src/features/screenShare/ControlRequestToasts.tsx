// The sharer's control requests (`controlStore.ts`): each viewer's request to control this
// device's screen is a toast naming the verified person, with Allow; closing it declines. Allow
// opens the control dialog, which says plainly what a grant means, offers the glow setting and the
// per-grant system-shortcut opt-in, and only then grants. Ignored, the request expires with the
// host's 30 s. Mounted once by the shell, so a request outlives any panel. Renders nothing itself.

import { useEffect, useRef, useState } from "react";

import { answerControlRequest } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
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
  const [asking, setAsking] = useState<Asking | null>(null);
  const [allowShortcuts, setAllowShortcuts] = useState(false);
  const shown = useRef(new Map<string, ToastId>());
  const nameOf = (accountId: string): string =>
    names.get(accountId)
    ?? (knownContactProfile(accountId)?.displayName.trim()
      || messages.people.unnamedPerson(accountId.slice(0, 4).toUpperCase()));
  const nameRef = useRef(nameOf);
  nameRef.current = nameOf;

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
        description: text.controlRequestBody,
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
  glow: boolean;
  allowShortcuts: boolean;
  availability?: "ready" | "accessibility" | "wayland" | "unsupported";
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
      <p data-part="control-note">{text.controlCtrlAltDel}</p>
      {availability === "accessibility" && (
        <p data-part="control-accessibility" role="alert">{text.controlAccessibility}</p>
      )}
      {availability === "wayland" && (
        <p data-part="control-wayland" role="alert">{text.controlWayland}</p>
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
