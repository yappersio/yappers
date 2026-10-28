// The lock screen's calls (test round 1, T30): an incoming call rings as "Incoming call" and
// nothing else -- never who is calling -- with Decline, and Accept, which asks for the password
// first (the request is kept and the password field takes focus; the owner answers once the app is
// unlocked). A call already running keeps running behind the lock, shown as a small "In a call"
// chip with Mute and Hang up. Neither names the friend, the channel or the Space.

import { Mic, MicOff, Phone, PhoneOff, Video } from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import "../../mobile/MobileCalls.css";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { keepAnswerRequest, type LockedCalls } from "./lockedCalls";
import {
  answerAfterUnlock,
  declineLockedRing,
  hangUpHeldCall,
  muteHeldCall,
  useLockedCalls,
} from "./lockCallRuntime";

export interface LockCallsViewProps {
  calls: LockedCalls;
  /** Accept was pressed on the ringing call: the password will answer it. */
  answering: boolean;
  /** The call the person pressed Accept on ended before the password was entered. */
  ended: boolean;
  onAccept(callId: string): void;
  onDecline(callId: string): void;
  onMute(): void;
  onHangUp(): void;
}

export function LockCallsView({
  calls,
  answering,
  ended,
  onAccept,
  onDecline,
  onMute,
  onHangUp,
}: LockCallsViewProps) {
  const { messages } = useI18n();
  const text = messages.lock;
  const { ring, held } = calls;
  const incoming = ring?.video ? messages.calls.incomingVideoCall : text.incomingCall;
  if (ring === null && held === null && !ended) return null;
  return (
    <div data-scope="lock" data-part="calls"
      className="hub-has-scope hub-scope-lock hub-has-part hub-part-calls"
    >
      {ring !== null && (
        <section data-scope="lock" data-part="ring" aria-label={incoming}
          className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring"
        >
          <span data-scope="lock" data-part="ring-icon" aria-hidden="true"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring-icon"
          >
            {ring.video ? <Video size={20} /> : <Phone size={20} />}
          </span>
          <div data-scope="lock" data-part="ring-copy"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring-copy"
          >
            <p data-scope="lock" data-part="ring-title" data-type="author" role="alert"
              className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring-title"
            >
              {incoming}
            </p>
            {answering && (
              <p data-scope="lock" data-part="ring-note" data-type="caption"
                className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring-note"
              >
                {text.answerNeedsPassword}
              </p>
            )}
          </div>
          <div data-scope="lock" data-part="ring-actions"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-ring-actions"
          >
            <HubButton
              variant="danger"
              size="sm"
              icon={<PhoneOff aria-hidden="true" size={16} />}
              onClick={() => onDecline(ring.callId)}
            >
              {text.decline}
            </HubButton>
            <HubButton
              variant="primary"
              size="sm"
              icon={ring.video
                ? <Video aria-hidden="true" size={16} /> : <Phone aria-hidden="true" size={16} />}
              pressed={answering}
              onClick={() => onAccept(ring.callId)}
            >
              {text.accept}
            </HubButton>
          </div>
        </section>
      )}
      {ended && ring === null && (
        <p data-scope="lock" data-part="call-ended" data-type="caption" role="status"
          className="hub-has-scope hub-scope-lock hub-has-part hub-part-call-ended"
        >
          {text.callEnded}
        </p>
      )}
      {held !== null && (
        <div data-scope="lock" data-part="held" role="group" aria-label={text.inCall}
          className="hub-has-scope hub-scope-lock hub-has-part hub-part-held"
        >
          <span data-scope="lock" data-part="held-dot" aria-hidden="true"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-held-dot"
          />
          <span data-scope="lock" data-part="held-label" data-type="caption"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-held-label"
          >
            {text.inCall}
          </span>
          <HubButton
            size="sm"
            pressed={held.muted}
            icon={
              held.muted ? (
                <MicOff aria-hidden="true" size={16} />
              ) : (
                <Mic aria-hidden="true" size={16} />
              )
            }
            onClick={onMute}
          >
            {held.muted ? text.unmute : text.mute}
          </HubButton>
          <HubButton
            size="sm"
            variant="danger"
            icon={<PhoneOff aria-hidden="true" size={16} />}
            onClick={onHangUp}
          >
            {text.hangUp}
          </HubButton>
        </div>
      )}
    </div>
  );
}

/**
 * The calls on the real stores. `onAnswerRequested` runs when Accept was pressed, so the password
 * field can take focus.
 */
export function LockCalls({ onAnswerRequested }: { onAnswerRequested(): void }) {
  const calls = useLockedCalls();
  const asked = useSyncExternalStore(
    answerAfterUnlock.subscribe,
    answerAfterUnlock.current,
    answerAfterUnlock.current,
  );
  const [ended, setEnded] = useState(false);

  // A ring that ended, or another that took its place, drops the request: the unlock answers
  // only the call Accept was pressed on, and the screen says that one ended.
  useEffect(() => {
    if (keepAnswerRequest(answerAfterUnlock, calls.ring) === "dropped") setEnded(true);
  }, [calls.ring]);

  return (
    <LockCallsView
      calls={calls}
      answering={asked !== null && asked === calls.ring?.callId}
      ended={ended}
      onAccept={(callId) => {
        setEnded(false);
        answerAfterUnlock.request(callId, calls.ring?.video === true);
        onAnswerRequested();
      }}
      onDecline={(callId) => {
        // Declining is a decision of its own: no request survives it, and no "ended" is told.
        answerAfterUnlock.cancel();
        setEnded(false);
        declineLockedRing(callId);
      }}
      onMute={muteHeldCall}
      onHangUp={hangUpHeldCall}
    />
  );
}
