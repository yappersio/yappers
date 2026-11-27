import { Plus, RotateCcw, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  scopedSetForumTags,
  SCOPED_FORUM_TAGS_MAX,
  SCOPED_FORUM_TAG_NAME_MAX,
  type ScopedForumTags,
} from "../../../bridge/scopedThreadsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubSwitch } from "../../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import { useForumTags } from "./useScopedThreadData";

/** A new tag's id: the highest id plus one (ids stay stable once a post names them). */
export function nextForumTagId(tags: ScopedForumTags["tags"]): number {
  return tags.reduce((highest, tag) => Math.max(highest, tag.id), 0) + 1;
}

/** The first grapheme of `value`: a tag has at most one emoji. */
export function oneEmoji(value: string): string | null {
  const first = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(value.trim())][0];
  return first === undefined ? null : first.segment;
}

/** Whether `draft` can be saved: every tag named (at most 20 characters) and at most 20 tags. */
export function forumTagsSavable(draft: ScopedForumTags): boolean {
  return (
    draft.tags.length <= SCOPED_FORUM_TAGS_MAX &&
    draft.tags.every((tag) => tag.name.trim().length > 0 && [...tag.name].length <= SCOPED_FORUM_TAG_NAME_MAX)
  );
}

/**
 * A forum channel's post tags in its settings (`manage_channels`): each tag a name and one emoji,
 * up to 20, and whether every post needs a tag. The whole list saves together. A new tag takes the
 * highest id plus one, so a tag's id never changes under the posts that name it.
 */
export function ScopedForumTagsSection({ spaceId, channelId }: { spaceId: string; channelId: string }) {
  const { messages } = useI18n();
  const text = messages.threads;
  const spacesText = messages.scopedSpaces;
  const { state, reload } = useForumTags(spaceId, channelId);
  const loaded = state.status === "ready" ? state.data : state.status === "error" ? state.data : null;
  const [draft, setDraft] = useState<ScopedForumTags | null>(null);
  const [saving, setSaving] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  // The draft starts from what the backend holds and follows it until the reader edits.
  const edited = useRef(false);
  useEffect(() => {
    if (loaded !== null && !edited.current) setDraft(loaded);
  }, [loaded]);

  function change(next: ScopedForumTags) {
    edited.current = true;
    setDraft(next);
  }

  async function save(tags: ScopedForumTags) {
    setSaving(true);
    try {
      await scopedSetForumTags(spaceId, channelId, {
        requireTag: tags.requireTag,
        tags: tags.tags.map((tag) => ({ ...tag, name: tag.name.trim() })),
      });
      if (!live.current) return;
      edited.current = false;
      reload();
      toast.show({ tone: "positive", title: text.forumTagsSaved });
    } catch (error) {
      toast.show({ tone: "danger", title: text.threadActionFailed, description: spacesText.errorMessage(commandErrorCode(error)) });
    } finally {
      if (live.current) setSaving(false);
    }
  }

  if (draft === null) {
    return (
      <section {...anatomyProps("section", { "data-scope": "space-forum-tags", "data-part": "root" })}>
        {state.status === "error" ? (
          <HubEmptyState
            kind="error"
            size="panel"
            title={text.forumTagsErrorTitle}
            description={spacesText.errorMessage(state.errorCode)}
            actions={
              <HubButton variant="secondary" size="sm" icon={<RotateCcw aria-hidden="true" size={16} />} onClick={reload}>
                {text.threadsRetry}
              </HubButton>
            }
          />
        ) : (
          <p data-type="caption">{text.forumTagsLoading}</p>
        )}
      </section>
    );
  }

  return (
    <section
      aria-label={text.forumTagsHeading}
      {...anatomyProps("section", { "data-scope": "space-forum-tags", "data-part": "root" })}
    >
      <h3 data-type="section-label" {...anatomyProps("h3", { "data-scope": "space-forum-tags", "data-part": "title" })}>
        {text.forumTagsHeading}
      </h3>
      <p data-type="caption" {...anatomyProps("p", { "data-scope": "space-forum-tags", "data-part": "hint" })}>
        {text.forumTagsHint}
      </p>
      {draft.tags.length === 0 && (
        <p data-type="caption" {...anatomyProps("p", { "data-scope": "space-forum-tags", "data-part": "empty" })}>
          {text.forumTagsEmpty}
        </p>
      )}
      <ul {...anatomyProps("ul", { "data-scope": "space-forum-tags", "data-part": "list" })}>
        {draft.tags.map((tag, index) => (
          <li key={tag.id} {...anatomyProps("li", { "data-scope": "space-forum-tags", "data-part": "row" })}>
            <span {...anatomyProps("span", { "data-scope": "space-forum-tags", "data-part": "emoji" })}>
              <HubTextField
                aria-label={text.forumTagEmojiLabel}
                value={tag.emoji ?? ""}
                disabled={saving}
                onChange={(event) =>
                  change({
                    ...draft,
                    tags: draft.tags.map((candidate, at) =>
                      at === index ? { ...candidate, emoji: oneEmoji(event.target.value) } : candidate,
                    ),
                  })
                }
              />
            </span>
            <HubTextField
              aria-label={text.forumTagNameLabel}
              value={tag.name}
              maxLength={SCOPED_FORUM_TAG_NAME_MAX}
              disabled={saving}
              onChange={(event) =>
                change({
                  ...draft,
                  tags: draft.tags.map((candidate, at) =>
                    at === index ? { ...candidate, name: event.target.value } : candidate,
                  ),
                })
              }
            />
            <HubIconButton
              label={text.forumTagRemove(tag.name)}
              size="sm"
              icon={<X aria-hidden="true" />}
              disabled={saving}
              onClick={() => change({ ...draft, tags: draft.tags.filter((_, at) => at !== index) })}
            />
          </li>
        ))}
      </ul>
      <div {...anatomyProps("div", { "data-scope": "space-forum-tags", "data-part": "actions" })}>
        <HubButton
          variant="secondary"
          size="sm"
          icon={<Plus aria-hidden="true" size={16} />}
          disabled={saving || draft.tags.length >= SCOPED_FORUM_TAGS_MAX}
          onClick={() =>
            change({ ...draft, tags: [...draft.tags, { id: nextForumTagId(draft.tags), name: "", emoji: null }] })
          }
        >
          {text.forumTagAdd}
        </HubButton>
      </div>
      <HubSwitch
        label={text.forumTagsRequire}
        checked={draft.requireTag}
        disabled={saving}
        onCheckedChange={(requireTag) => change({ ...draft, requireTag })}
      />
      <div {...anatomyProps("div", { "data-scope": "space-forum-tags", "data-part": "save" })}>
        <HubButton
          variant="primary"
          size="sm"
          state={saving ? "busy" : "idle"}
          disabled={JSON.stringify(draft) === JSON.stringify(loaded) || !forumTagsSavable(draft)}
          onClick={() => void save(draft)}
        >
          {text.forumTagsSave}
        </HubButton>
      </div>
    </section>
  );
}
