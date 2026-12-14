// The call's Soundboard button (design 2026-11-18 soundboard.md 6.1): on a desktop it sits in
// the stage bar between screen share and the settings and opens the panel as a popover; on a
// phone it is one of the strip's actions and opens the panel as a bottom sheet. The voice panel
// at the foot of the navigation holds it too, among its keys (`SoundboardVoicePanelKey`), so the
// pads are one press away without opening the call. It waits for the call's media, and says so
// when the account's role in the Space has no `use_soundboard`. Manage sounds opens the Space's
// (the group's) Sounds settings over the call; an empty pad opens the upload dialog.

import { AudioLines } from "lucide-react";
import { useId, useMemo, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { MobileSelectionSheet } from "../../mobile/MobileSelectionSheet";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { useCallStrip, type CallStripModel } from "../calls/useCallStrip";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import { SoundboardHeaderActions, SoundboardPanel } from "./SoundboardPanel";
import { SoundUploadDialog } from "./SoundUploadDialog";
import { SpaceSoundsDialog } from "./SpaceSoundsSection";
import { useSoundboardAccount, useSoundboardCallPeople } from "./soundboardStore";
import { useSoundboardAccess } from "./useSoundboard";

/** Over the call it is a call part; in the voice panel it is one of the panel's keys. */
type Placement = { voicePart?: undefined } | { voicePart: string };

export function SoundboardCallButton({ model, voicePart, barSize }: {
  model: CallStripModel;
  /** The stage bar's key size; the phone's strip keeps its own. */
  barSize?: "md";
} & Placement) {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  useSoundboardAccount(useLocalAccountId());
  const access = useSoundboardAccess(model.scope);
  // One row per other person (a person on two devices has one), for the voice settings' list.
  const others = useMemo(() => {
    const seen = new Set<string>();
    return model.people.filter((person) => !person.isLocal && !seen.has(person.accountId) && seen.add(person.accountId))
      .map((person) => ({ accountId: person.accountId, name: person.name }));
  }, [model.people]);
  useSoundboardCallPeople(others);
  const mobile = isMobileRuntime();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [managing, setManaging] = useState(false);
  const [adding, setAdding] = useState(false);
  const [addingPersonal, setAddingPersonal] = useState(false);
  // The credits replace the pads until Back; the header's menu opens them, so they live here.
  const [credits, setCredits] = useState(false);
  // The popover's own close, for the header's Manage sounds (outside the popover's content).
  const closePopover = useRef<(() => void) | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const sheetId = useId();
  const spaceId = access.scope.kind === "space" ? access.scope.spaceId : null;
  // The dialogs live here, outside the popover or the sheet, which close as they open.
  const manage = (close: () => void) => () => {
    close();
    setManaging(true);
  };
  const add = (close: () => void) => spaceId === null || !access.manage ? undefined : () => {
    close();
    setAdding(true);
  };
  // Anyone may fill their own library, in any call.
  const addPersonal = (close: () => void) => () => {
    close();
    setAddingPersonal(true);
  };
  const icon = <AudioLines size={18} />;
  const part = voicePart === undefined ? { "data-call-part": "soundboard" } : { "data-voice-part": voicePart };
  const size = voicePart !== undefined || !mobile ? "md" as const : barSize;
  const dialog = (
    <>
      {spaceId !== null && access.manage && (
        <>
          <SpaceSoundsDialog spaceId={spaceId} open={managing} onClose={() => setManaging(false)} />
          {adding && <SoundUploadDialog spaceId={spaceId} sound={null} onClose={() => setAdding(false)} />}
        </>
      )}
      {addingPersonal && (
        <SoundUploadDialog target={{ kind: "personal", sound: null }} onClose={() => setAddingPersonal(false)} />
      )}
    </>
  );

  if (!model.ready || !access.use) {
    return (
      <HubIconButton size={size} disabled {...part}
        label={access.use ? text.open : text.notAllowed} aria-haspopup="dialog" icon={icon} />
    );
  }

  if (mobile) {
    return (
      <>
        <HubIconButton ref={trigger} size={size} label={text.open} pressed={voicePart === undefined ? sheetOpen : undefined} aria-haspopup="dialog"
          aria-expanded={sheetOpen} aria-controls={sheetOpen ? sheetId : undefined} icon={icon}
          {...part} onClick={() => setSheetOpen(!sheetOpen)} />
        {sheetOpen && (
          <MobileSelectionSheet id={sheetId} label={text.open} opener={trigger.current}
            onClose={() => { setSheetOpen(false); setCredits(false); }}
            actions={<SoundboardHeaderActions access={access} onManage={manage(() => setSheetOpen(false))}
              onCredits={() => setCredits(true)} />}>
            <SoundboardPanel access={access} mobile onManage={manage(() => setSheetOpen(false))}
              onAdd={add(() => setSheetOpen(false))} onAddPersonal={addPersonal(() => setSheetOpen(false))}
              credits={credits} onCredits={setCredits} />
          </MobileSelectionSheet>
        )}
        {dialog}
      </>
    );
  }

  return (
    <>
      <HubPopover
        label={text.open}
        title={text.open}
        closeLabel={messages.common.close}
        size="lg"
        headerActions={<SoundboardHeaderActions access={access}
          onManage={manage(() => closePopover.current?.())} onCredits={() => setCredits(true)} />}
        onOpenChange={(open) => { if (!open) setCredits(false); }}
        trigger={{
          render: (props) => (
            <button
              {...anatomyProps("button", {
                ...props,
                className: "hub-icon-button",
                "data-scope": "icon-button",
                "data-part": "root",
                "data-size": "md",
                "data-tone": "neutral",
                // Over the call the open panel shows as pressed; the voice panel's keys keep that
                // fill for Mute and Deafen, so there it opens like Voice settings does.
                ...(voicePart === undefined ? {
                  "data-pressed": props["aria-expanded"] ? "" : undefined,
                  "aria-pressed": props["aria-expanded"],
                } : {}),
                ...part,
                "aria-label": text.open,
              })}
            >
              <span data-scope="icon-button" data-part="icon" aria-hidden="true"
                className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
                {icon}
              </span>
            </button>
          ),
        }}
        renderContent={({ close }) => {
          closePopover.current = () => close();
          return (
            <SoundboardPanel access={access} mobile={false} onManage={manage(() => close())}
              onAdd={add(() => close())} onAddPersonal={addPersonal(() => close())}
              credits={credits} onCredits={setCredits} />
          );
        }}
      />
      {dialog}
    </>
  );
}

/**
 * The voice panel's Soundboard key, between Camera and Voice settings. It reads the call the way
 * the call bar does; while that model is not there yet it holds its cell, disabled, so the row of
 * keys never shifts.
 */
export function SoundboardVoicePanelKey({ part = "panel-soundboard" }: { part?: string }) {
  const { messages } = useI18n();
  const model = useCallStrip();
  if (model === null) {
    return (
      <HubIconButton size="md" disabled data-voice-part={part} label={messages.voice.soundboard.open}
        aria-haspopup="dialog" icon={<AudioLines size={18} />} />
    );
  }
  return <SoundboardCallButton model={model} voicePart={part} />;
}
