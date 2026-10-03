import { Ban } from "lucide-react";
import {
  Fragment,
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { TimelineGroupInfo } from "../../shared/ui/composite/HubTimeline";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import {
  scopedBlockedRunShown,
  withRevealed,
  type ScopedMessageGroup,
  type ScopedTimelineGroup,
} from "./scopedTimelineAdapter";

export interface ScopedBlockedBarProps {
  /** How many messages the row stands for. */
  count: number;
  /** The messages show below the row. */
  shown: boolean;
  /** The id of the element that holds the shown messages (`aria-controls` while shown). */
  controls?: string;
  onToggle(): void;
  onKeyDown?(event: KeyboardEvent<HTMLButtonElement>): void;
}

/**
 * The row that stands in for messages from someone the reader blocked (plan
 * slice S40), as Discord collapses them: "N messages from someone you
 * blocked" and Show, which turns into Hide while they show. One line of a
 * fixed height in every state, so showing or hiding never moves the row
 * itself. The ref is the toggle's (list keyboards move focus onto it).
 */
export const ScopedBlockedBar = forwardRef<HTMLButtonElement, ScopedBlockedBarProps>(
  function ScopedBlockedBar({ count, shown, controls, onToggle, onKeyDown }, ref) {
    const { messages } = useI18n();
    const text = messages.scopedSpaces;
    const labelId = useId();
    return (
      <div data-scope="blocked-messages" data-part="bar" data-state={shown ? "open" : "closed"}
        className="hub-has-scope hub-scope-blocked-messages hub-has-part hub-part-bar"
      >
        <span data-scope="blocked-messages" data-part="icon" aria-hidden="true"
          className="hub-has-scope hub-scope-blocked-messages hub-has-part hub-part-icon"
        >
          <Ban size={14} />
        </span>
        <span
          id={labelId}
          data-scope="blocked-messages"
          data-part="label"
          data-type="meta"
          data-truncate=""
          className="hub-has-scope hub-scope-blocked-messages hub-has-part hub-part-label"
        >
          {text.blockedMessages(count)}
        </span>
        <HubButton
          ref={ref}
          type="button"
          variant="link"
          size="xs"
          aria-expanded={shown}
          aria-controls={shown ? controls : undefined}
          aria-describedby={labelId}
          onClick={onToggle}
          onKeyDown={onKeyDown}
        >
          {shown ? text.blockedHide : text.blockedShow}
        </HubButton>
      </div>
    );
  },
);

/**
 * The blocked messages a reader showed in one channel, by id: a store the
 * runs read one by one (`useSyncExternalStore`), so showing a run renders
 * that run alone and the timeline's group renderer never changes.
 */
export interface RevealedStore {
  get(): ReadonlySet<string>;
  set(next: ReadonlySet<string>): void;
  subscribe(listener: () => void): () => void;
}

export function createRevealedStore(): RevealedStore {
  let revealed: ReadonlySet<string> = new Set();
  const listeners = new Set<() => void>();
  return {
    get: () => revealed,
    set(next) {
      if (next === revealed) return;
      revealed = next;
      for (const listener of [...listeners]) listener();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/**
 * One collapsed run of blocked authors' messages in the timeline: the row
 * (`ScopedBlockedBar`), and under it, once shown, the run's author groups as
 * the timeline draws them. Show and Hide hold the row exactly where it is
 * (`info.holdPosition`), so the growth or the shrink happens below it. A jump
 * to one of the run's messages shows it (and keeps it shown); Hide during
 * that jump's highlight hides it at once.
 */
export const ScopedBlockedRun = memo(function ScopedBlockedRun({
  group,
  info,
  store,
  renderAuthorGroup,
}: {
  group: ScopedTimelineGroup;
  info: TimelineGroupInfo;
  store: RevealedStore;
  renderAuthorGroup(group: ScopedMessageGroup, info: TimelineGroupInfo): ReactNode;
}) {
  const bodyId = useId();
  const toggleRef = useRef<HTMLButtonElement>(null);
  const stored = useSyncExternalStore(
    store.subscribe,
    () => scopedBlockedRunShown(group, store.get()),
    () => scopedBlockedRunShown(group, store.get()),
  );
  // The highlight a Hide dismissed while it lasted.
  const [dismissed, setDismissed] = useState<string | null>(null);
  const jumped = info.highlightedKey !== null && info.highlightedKey !== dismissed;
  const shown = stored || jumped;
  const { holdPosition, highlightedKey } = info;
  const toggle = useCallback(() => {
    if (toggleRef.current !== null) holdPosition(toggleRef.current);
    if (shown && jumped) setDismissed(highlightedKey);
    store.set(withRevealed(store.get(), messageIds(group), !shown));
  }, [group, highlightedKey, holdPosition, jumped, shown, store]);
  // A jump keeps its run shown after the highlight ends.
  useEffect(() => {
    if (jumped && !stored) store.set(withRevealed(store.get(), messageIds(group), true));
  }, [group, jumped, store, stored]);

  return (
    <div data-scope="blocked-messages" data-part="root" data-state={shown ? "open" : "closed"}
      className="hub-has-scope hub-scope-blocked-messages hub-has-part hub-part-root"
    >
      <ScopedBlockedBar
        ref={toggleRef}
        count={group.messages.length}
        shown={shown}
        controls={bodyId}
        onToggle={toggle}
      />
      {shown && group.blocked !== null && (
        <div id={bodyId} data-scope="blocked-messages" data-part="body"
          className="hub-has-scope hub-scope-blocked-messages hub-has-part hub-part-body"
        >
          {group.blocked.map((authorGroup) => (
            <Fragment key={authorGroup.key}>{renderAuthorGroup(authorGroup, info)}</Fragment>
          ))}
        </div>
      )}
    </div>
  );
});

function messageIds(group: ScopedTimelineGroup): string[] {
  return group.messages.map((message) => message.messageId);
}

/**
 * The small "Blocked" notice beside a voice participant's name (plan slice
 * S40): the participant stays in the channel, and this device plays nothing
 * of it, which the notice says for assistive technology too.
 */
export function ScopedVoiceBlockedTag() {
  const { messages } = useI18n();
  const text = messages.voice;
  return (
    <span data-scope="voice-blocked" data-part="root"
      className="hub-has-scope hub-scope-voice-blocked hub-has-part hub-part-root"
    >
      <Ban aria-hidden="true" size={12} />
      <span data-scope="voice-blocked" data-part="label" data-type="badge"
        className="hub-has-scope hub-scope-voice-blocked hub-has-part hub-part-label"
      >
        {text.blocked}
      </span>
      <HubVisuallyHidden>{text.blockedHint}</HubVisuallyHidden>
    </span>
  );
}
