import { useEffect, useRef, useState } from "react";

import { SCOPED_THREAD_TAGS_MAX, SCOPED_THREAD_TITLE_MAX } from "../../../bridge/scopedThreadDto";
import { scopedStartThread, type ScopedForumTags, type ScopedThreadStarted } from "../../../bridge/scopedThreadsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { HubFormDialog } from "../../../shared/ui/overlay/HubFormDialog";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import { validThreadTitle } from "./threadModel";

/** What the dialog may be missing: the first thing it refuses a submit for. */
export type NewThreadProblem = "title" | "body" | "tag" | null;

/**
 * Why a new thread or post cannot be sent yet (pure): no usable title, no text, or no tag where
 * the forum needs one.
 */
export function newThreadProblem(
  input: { title: string; body: string; tags: readonly number[] },
  requireTag: boolean,
): NewThreadProblem {
  if (!validThreadTitle(input.title)) return "title";
  if (input.body.trim().length === 0) return "body";
  if (requireTag && input.tags.length === 0) return "tag";
  return null;
}

/**
 * "New thread" (from a channel's Threads list) and "New post" (a forum): a title, the first
 * message, and -- for a forum post -- tags, at least one when the forum needs a tag. A thread
 * started here is not tied to a message. The dialog closes and hands the new thread to
 * `onStarted` once the backend has it; a refusal shows in the dialog.
 */
export function ScopedNewThreadDialog({
  open,
  mode,
  spaceId,
  channelId,
  forumTags,
  onStarted,
  onClose,
}: {
  open: boolean;
  mode: "thread" | "post";
  spaceId: string;
  channelId: string;
  /** A forum's tags: the post's tag picker; absent for a plain thread. */
  forumTags: ScopedForumTags | null;
  onStarted(started: ScopedThreadStarted): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const spacesText = messages.scopedSpaces;
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [tags, setTags] = useState<number[]>([]);
  const [problem, setProblem] = useState<NewThreadProblem>(null);
  const titleRef = useRef<HTMLInputElement>(null);
  const bodyRef = useRef<HTMLTextAreaElement>(null);
  // A forum with no tags to pick cannot ask for one.
  const requireTag = mode === "post" && forumTags?.requireTag === true && forumTags.tags.length > 0;

  // Each opening starts empty.
  useEffect(() => {
    if (!open) return;
    setTitle("");
    setBody("");
    setTags([]);
    setProblem(null);
  }, [open]);

  function toggle(id: number) {
    setProblem(null);
    setTags((current) =>
      current.includes(id)
        ? current.filter((tag) => tag !== id)
        : current.length >= SCOPED_THREAD_TAGS_MAX
          ? current
          : [...current, id],
    );
  }

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={mode === "post" ? text.forumPostDialogTitle : text.threadCreateTitle}
      size="md"
      initialFocus={titleRef}
      dirty={title.length > 0 || body.length > 0 || tags.length > 0}
      submitLabel={mode === "post" ? text.forumPostSubmit : text.threadCreateSubmit}
      onSubmit={async () => {
        const found = newThreadProblem({ title, body, tags }, requireTag);
        setProblem(found);
        if (found === "title") titleRef.current?.focus();
        else if (found === "body") bodyRef.current?.focus();
        if (found !== null) return undefined;
        try {
          const started = await scopedStartThread(spaceId, channelId, title.trim(), body, tags);
          onClose();
          onStarted(started);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: spacesText.errorMessage(commandErrorCode(error)) };
        }
      }}
    >
      <div {...anatomyProps("div", { "data-scope": "space-thread-form", "data-part": "fields" })}>
        <HubField
          label={mode === "post" ? text.forumPostTitleLabel : text.threadNameLabel}
          error={problem === "title" ? (mode === "post" ? text.forumPostTitleRequired : text.threadNameRequired) : null}
          messageLines={1}
          required
        >
          <HubTextField
            ref={titleRef}
            value={title}
            maxLength={SCOPED_THREAD_TITLE_MAX}
            onChange={(event) => {
              setTitle(event.target.value);
              setProblem(null);
            }}
          />
        </HubField>
        <HubField
          label={mode === "post" ? text.forumPostBodyLabel : text.threadFirstMessageLabel}
          error={problem === "body" ? text.forumPostBodyRequired : null}
          messageLines={1}
          required
        >
          <HubTextArea
            ref={bodyRef}
            value={body}
            rowsMin={4}
            rowsMax={10}
            onChange={(event) => {
              setBody(event.target.value);
              setProblem(null);
            }}
          />
        </HubField>
        {mode === "post" && forumTags !== null && forumTags.tags.length > 0 && (
          <fieldset
            aria-describedby={problem === "tag" ? "new-post-tag-error" : undefined}
            {...anatomyProps("fieldset", { "data-scope": "space-thread-form", "data-part": "tags" })}
          >
            <legend data-type="field-label">
              {text.forumPostTagsLabel}
              <span data-type="caption">{` ${text.forumPostTagsHint(SCOPED_THREAD_TAGS_MAX)}`}</span>
            </legend>
            <div {...anatomyProps("div", { "data-scope": "space-thread-form", "data-part": "tag-list" })}>
              {forumTags.tags.map((tag) => (
                <button
                  key={tag.id}
                  type="button"
                  aria-pressed={tags.includes(tag.id)}
                  {...anatomyProps("button", { "data-scope": "space-forum-tag", "data-part": "chip" })}
                  onClick={() => toggle(tag.id)}
                >
                  {tag.emoji !== null && <span aria-hidden="true">{tag.emoji}</span>}
                  <span data-user-text="">{tag.name}</span>
                </button>
              ))}
            </div>
            {problem === "tag" && (
              <p id="new-post-tag-error" role="alert" data-type="caption" {...anatomyProps("p", { "data-scope": "space-thread-form", "data-part": "error" })}>
                {text.forumPostTagRequired}
              </p>
            )}
          </fieldset>
        )}
      </div>
    </HubFormDialog>
  );
}
