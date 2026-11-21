// The call's Soundboard button (design 2026-11-18 soundboard.md 6.1): on a desktop it sits in
// the stage bar between screen share and the settings and opens the panel as a popover; on a
// phone it is one of the strip's actions and opens the panel as a bottom sheet. It waits for
// the call's media, and says so when the account's role in the Space has no `use_soundboard`.
// Manage sounds opens the Space's (the group's) Sounds settings over the call.

import { AudioLines } from "lucide-react";
import { useId, useMemo, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { MobileSelectionSheet } from "../../mobile/MobileSelectionSheet";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import type { CallStripModel } from "../calls/useCallStrip";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import { SoundboardPanel } from "./SoundboardPanel";
import { SpaceSoundsDialog } from "./SpaceSoundsSection";
import { useSoundboardAccount, useSoundboardCallPeople } from "./soundboardStore";
import { useSoundboardAccess } from "./useSoundboard";

export function SoundboardCallButton({ model }: { model: CallStripModel }) {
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
  const trigger = useRef<HTMLButtonElement>(null);
  const sheetId = useId();
  const spaceId = access.scope.kind === "space" ? access.scope.spaceId : null;
  const manage = (close: () => void) => () => {
    close();
    setManaging(true);
  };
  const icon = <AudioLines size={18} />;
  const dialog = spaceId !== null && access.manage && (
    <SpaceSoundsDialog spaceId={spaceId} open={managing} onClose={() => setManaging(false)} />
  );

  if (!model.ready || !access.use) {
    return (
      <HubIconButton size={mobile ? undefined : "md"} disabled data-call-part="soundboard"
        label={access.use ? text.open : text.notAllowed} aria-haspopup="dialog" icon={icon} />
    );
  }

  if (mobile) {
    return (
      <>
        <HubIconButton ref={trigger} label={text.open} pressed={sheetOpen} aria-haspopup="dialog"
          aria-expanded={sheetOpen} aria-controls={sheetOpen ? sheetId : undefined} icon={icon}
          data-call-part="soundboard" onClick={() => setSheetOpen(!sheetOpen)} />
        {sheetOpen && (
          <MobileSelectionSheet id={sheetId} label={text.open} opener={trigger.current}
            onClose={() => setSheetOpen(false)}>
            <SoundboardPanel access={access} mobile onManage={manage(() => setSheetOpen(false))} />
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
                "data-pressed": props["aria-expanded"] ? "" : undefined,
                "aria-pressed": props["aria-expanded"],
                "data-call-part": "soundboard",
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
        renderContent={({ close }) => (
          <SoundboardPanel access={access} mobile={false} onManage={manage(() => close())} />
        )}
      />
      {dialog}
    </>
  );
}
