import { useEffect, useState } from "react";
import { Mic } from "lucide-react";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import { holdScreenPushToTalk } from "../features/scopedSpaces/useScopedVoiceOwner";

/** Push to talk on a phone (#30): held, the microphone sends; let go, or the app left, it stops. */
export function MobilePushToTalk({ disabled }: { disabled: boolean }) {
  const copy = useMobileVoiceCopy();
  // The button lights at the touch; the gate's own state comes back from the backend later.
  const [held, setHeld] = useState(false);
  const hold = (next: boolean) => { setHeld(next); holdScreenPushToTalk(next); };
  const release = () => { if (held) hold(false); };
  useEffect(() => {
    const hidden = () => { if (document.visibilityState === "hidden") hold(false); };
    document.addEventListener("visibilitychange", hidden);
    return () => {
      document.removeEventListener("visibilitychange", hidden);
      holdScreenPushToTalk(false);
    };
  }, []);
  useEffect(() => { if (disabled) hold(false); }, [disabled]);
  return <button type="button" className="mobile-voice-ptt" data-held={held || undefined}
    disabled={disabled} aria-pressed={held}
    onPointerDown={event => {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      hold(true);
    }}
    onPointerUp={release} onPointerCancel={release} onLostPointerCapture={release}
    onContextMenu={event => event.preventDefault()}
    onKeyDown={event => {
      if (!event.repeat && (event.key === " " || event.key === "Enter")) {
        event.preventDefault(); hold(true);
      }
    }}
    onKeyUp={event => { if (event.key === " " || event.key === "Enter") release(); }}
    onBlur={release}>
    <Mic aria-hidden="true" /><span>{held ? copy.talking : copy.holdToTalk}</span>
  </button>;
}
