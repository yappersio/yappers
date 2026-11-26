// The Space's word filter, as a moderator edits it (test round 1, T34b; Discord's AutoMod keyword
// list is the model). The Space's own words are chips grouped by what happens on a match -- mask,
// hold for review, block -- added a few at a time (comma separated; a final `*` makes a prefix entry,
// `salak*`), with the action they take chosen beside the field; the two built-in lists each get an
// action or stay off; held messages wait 1 to 90 days. Nothing is saved until Save: the draft is the
// editor's, the saved rule is the Space's, and the limits (1,000 words of 64 bytes) are on screen
// before the save, not after a refusal.
//
// The filter is read through the bridge when the section opens and again whenever the Space says it
// changed. A draft with no changes takes the new rule at once; a draft with changes is kept, and the
// editor says another moderator saved meanwhile and offers to reload. Saving a rule that stops
// filtering words asks first through the shared confirm.

import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";

import {
  scopedWordFilter,
  SCOPED_WORD_FILTER_ENTRY_BYTES,
  SCOPED_WORD_FILTER_LISTS,
  SCOPED_WORD_FILTER_MAX_ENTRIES,
  SCOPED_WORD_FILTER_MAX_HOLD_DAYS,
  type ScopedWordFilterAction,
  type ScopedWordFilterList,
} from "../../bridge/scopedWordFilterBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { saveScopedWordFilterAction } from "./scopedWordFilterActions";
import { useSpaceInvalidation } from "./useSpaceInvalidation";
import { createWordFilterEditor } from "./wordFilterEditorController";
import { editorCanSave, editorDirty, type EditorState } from "./wordFilterEditorModel";
import { entryBytes, groupEntries, presetAction } from "./wordFilterModel";

const ACTIONS: readonly ScopedWordFilterAction[] = ["mask", "hold", "block"];
/** The value of a built-in list's select while it is off. */
const OFF = "off";

export interface WordFilterEditorViewProps {
  state: EditorState;
  onInput(text: string): void;
  onAction(action: ScopedWordFilterAction): void;
  onAdd(): void;
  onRemove(index: number): void;
  onPreset(list: ScopedWordFilterList, action: ScopedWordFilterAction | null): void;
  onHoldDays(days: number): void;
  onSave(): void;
  onRevert(): void;
  onReload(): void;
  onRetry(): void;
}

export function ScopedWordFilterEditorView({
  state,
  onInput,
  onAction,
  onAdd,
  onRemove,
  onPreset,
  onHoldDays,
  onSave,
  onRevert,
  onReload,
  onRetry,
}: WordFilterEditorViewProps) {
  const { localeTag, messages } = useI18n();
  const decimalSeparator = new Intl.NumberFormat(localeTag).formatToParts(1.1)
    .find(part => part.type === "decimal")?.value === "," ? "," : ".";
  const text = messages.wordFilter.section;
  const errors = messages.scopedSpaces;
  const outcome =
    state.phase === "loading" || state.phase === "error" || state.draft === null ||
    state.saved === null || !state.saved.canModerate ? null : state.outcome;
  // A save that went through is a toast (#23); only a failure keeps its line under the actions.
  useEffect(() => {
    if (outcome === null || outcome.kind === "failed") return;
    toast.show({ tone: outcome.kind === "saved" ? "positive" : "info", title: outcome.kind === "saved" ? text.saved : text.nothingChanged,
      dedupeKey: "word-filter", owner: "space-settings" });
  }, [outcome, text]);

  const added = state.phase === "ready" && state.saved?.canModerate ? state.lastAdded : 0;
  useEffect(() => {
    if (added > 0) toast.show({ tone: "positive", title: text.added(added), dedupeKey: "word-filter-added", owner: "space-settings" });
  }, [added, text]);

  if (state.phase === "loading") {
    return (
      <div data-scope="word-filter" data-part="loading" role="status" aria-label={text.loading}
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-loading"
      >
        <HubSkeleton shape="line" width="long" />
        <HubSkeleton shape="line" width="medium" />
      </div>
    );
  }
  if (state.phase === "error" || state.draft === null || state.saved === null) {
    return (
      <HubEmptyState
        kind="error"
        title={text.loadFailedTitle}
        description={errors.errorMessage(state.errorCode)}
        actions={
          <HubButton type="button" variant="secondary" size="sm" onClick={onRetry}>
            {errors.retry}
          </HubButton>
        }
      />
    );
  }

  if (!state.saved.canModerate) {
    return (
      <p data-scope="word-filter" data-part="lead" data-type="caption" role="status"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-lead"
      >
        {text.noPermission}
      </p>
    );
  }
  const { draft } = state;
  const dirty = editorDirty(state);
  const groups = groupEntries(draft);
  const problem = state.failures[0] ?? null;
  const typedBytes = entryBytes(state.input.replace(/\*+$/u, "").trim());
  const actionOptions = ACTIONS.map((action) => ({ value: action, label: text.actions[action] }));
  const presetOptions: SelectOption[] = [
    { value: OFF, label: text.presetOff },
    ...ACTIONS.map((action) => ({ value: action, label: text.actions[action] })),
  ];
  const problemLine =
    problem === null
      ? null
      : text.entryProblem(problem.problem, problem.problem === "duplicate" ? problem.label : "");

  return (
    <div data-scope="word-filter" data-part="editor"
      className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-editor"
    >
      <p data-scope="word-filter" data-part="lead" data-type="caption"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-lead"
      >
        {text.filterLead}
      </p>

      <form
        noValidate
        data-scope="word-filter"
        data-part="add"
        onSubmit={(event) => {
          event.preventDefault();
          onAdd();
        }}
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-add"
      >
        <HubField
          label={text.addLabel}
          description={text.addHint}
          error={problemLine}
          counter={
            typedBytes > 0 ? (
              <span data-numeric="">{`${typedBytes} / ${SCOPED_WORD_FILTER_ENTRY_BYTES}`}</span>
            ) : undefined
          }
          messageLines={2}
        >
          <HubTextField
            value={state.input}
            placeholder={text.addPlaceholder}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => onInput(event.target.value)}
          />
        </HubField>
        <div data-scope="word-filter" data-part="add-row"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-add-row"
        >
          <HubSegmented
            label={text.actionLabel}
            options={actionOptions}
            value={state.action}
            onValueChange={(value) => {
              const action = ACTIONS.find((candidate) => candidate === value);
              if (action !== undefined) onAction(action);
            }}
          />
          <HubButton type="submit" variant="secondary" size="sm">
            {text.addAction}
          </HubButton>
        </div>
        <p data-scope="word-filter" data-part="action-hint" data-type="caption"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-action-hint"
        >
          {text.actionHints[state.action]}
        </p>

      </form>

      <div data-scope="word-filter" data-part="entries"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-entries"
      >
        {draft.entries.length === 0 ? (
          <p data-scope="word-filter" data-part="empty" data-type="caption"
            className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-empty"
          >
            {text.noEntries}
          </p>
        ) : (
          ACTIONS.filter((action) => groups[action].length > 0).map((action) => (
            <section
              key={action}
              data-scope="word-filter"
              data-part="group"
              data-action={action}
              aria-label={text.groupTitle(action, groups[action].length)}
              className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group"
            >
              <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
                className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
              >
                {text.groupTitle(action, groups[action].length)}
              </h5>
              <ul data-scope="word-filter" data-part="chips"
                className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-chips"
              >
                {groups[action].map(({ entry, index }) => {
                  const label = entry.matchMode === "prefix" ? `${entry.text}*` : entry.text;
                  return (
                    <li
                      key={`${entry.matchMode}:${entry.text}`}
                      data-scope="word-filter"
                      data-part="chip"
                      data-match={entry.matchMode}
                      className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-chip"
                    >
                      <span
                        data-scope="word-filter"
                        data-part="chip-text"
                        data-type="body"
                        aria-label={entry.matchMode === "prefix" ? text.prefixEntry(label) : undefined}
                        className={
                          "hub-has-scope " +
                          "hub-scope-word-filter " +
                          "hub-has-part " +
                          "hub-part-chip-text"
                        }
                      >
                        {label}
                      </span>
                      <HubIconButton
                        label={text.removeEntry(label)}
                        size="sm"
                        icon={<CloseIcon aria-hidden="true" size={12} />}
                        onClick={() => onRemove(index)}
                      />
                    </li>
                  );
                })}
              </ul>
            </section>
          ))
        )}
      </div>

      <div data-scope="word-filter" data-part="presets"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-presets"
      >
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {text.presetsTitle}
        </h5>
        <p data-scope="word-filter" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-lead"
        >
          {text.presetsLead}
        </p>
        {SCOPED_WORD_FILTER_LISTS.map((list) => (
          <div key={list} data-scope="word-filter" data-part="preset"
            className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-preset"
          >
            <span data-scope="word-filter" data-part="preset-name" data-type="body"
              className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-preset-name"
            >
              {text.presetNames[list]}
            </span>
            <HubSelect
              label={text.presetNames[list]}
              labelVisibility="hidden"
              value={presetAction(draft, list) ?? OFF}
              options={presetOptions}
              placeholder={text.presetOff}
              onValueChange={(value) =>
                onPreset(list, ACTIONS.find((candidate) => candidate === value) ?? null)
              }
            />
          </div>
        ))}
      </div>

      <HubField
        label={text.holdDaysLabel}
        description={text.holdDaysHint}
        messageLines={2}
      >
        <HubNumberField
          value={draft.holdDays}
          min={1}
          max={SCOPED_WORD_FILTER_MAX_HOLD_DAYS}
          unit={text.holdDaysUnit}
          rangeMessage={text.holdDaysRange}
          decrementLabel={text.holdDaysDecrement}
          incrementLabel={text.holdDaysIncrement}
          decimalSeparator={decimalSeparator}
          onCommit={onHoldDays}
        />
      </HubField>

      {state.changedElsewhere && (
        <HubCallout
          tone="warning"
          title={text.changedElsewhereTitle}
          actions={
            <HubButton type="button" variant="secondary" size="sm" onClick={onReload}>
              {text.reload}
            </HubButton>
          }
        >
          {text.changedElsewhere}
        </HubCallout>
      )}

      <p data-scope="word-filter" data-part="limits" data-type="caption" data-numeric=""
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-limits"
      >
        {text.limits(
          draft.entries.length,
          SCOPED_WORD_FILTER_MAX_ENTRIES,
          SCOPED_WORD_FILTER_ENTRY_BYTES,
        )}
      </p>
      <div data-scope="word-filter" data-part="actions"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-actions"
      >
        <HubButton
          type="button"
          variant="primary"
          size="sm"
          state={Boolean(state.saving) ? "busy" : "idle"}
          disabled={!editorCanSave(state)}
          onClick={onSave}
        >
          {text.save}
        </HubButton>
        <HubButton
          type="button"
          variant="ghost"
          size="sm"
          disabled={!dirty || state.saving}
          onClick={onRevert}
        >
          {text.revert}
        </HubButton>
      </div>
      <p
        data-scope="word-filter"
        data-part="outcome"
        data-type="caption"
        data-tone="danger"
        role="alert"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-outcome"
      >
        {outcome?.kind === "failed" ? `${text.saveFailed} ${errors.errorMessage(outcome.errorCode)}` : null}
      </p>
      <p data-scope="word-filter" data-part="honesty" data-type="caption"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-honesty"
      >
        {text.honesty}
      </p>
    </div>
  );
}

/** The editor on a Space: reads its filter, follows its changes, saves what the moderator drafts. */
export function ScopedWordFilterEditor({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  // The controller reads its words when it speaks, so a language change reaches it without a new one.
  const words = useRef(messages.wordFilter.section);
  words.current = messages.wordFilter.section;
  const editor = useMemo(
    () =>
      createWordFilterEditor({
        load: () => scopedWordFilter(spaceId),
        save: (rule) => saveScopedWordFilterAction(spaceId, rule),
        confirm,
        text: () => words.current,
      }),
    [confirm, spaceId],
  );
  const state = useSyncExternalStore(editor.subscribe, editor.getState, editor.getState);

  useEffect(() => {
    void editor.start();
    return () => editor.stop();
  }, [editor]);
  // Another moderator's save, or this device's own: read again, unless a save of ours is under way.
  useSpaceInvalidation(spaceId, () => editor.changed());

  return (
    <ScopedWordFilterEditorView
      state={state}
      onInput={(text) => editor.dispatch({ type: "input", text })}
      onAction={(action) => editor.dispatch({ type: "chooseAction", action })}
      onAdd={() => editor.dispatch({ type: "add" })}
      onRemove={(index) => editor.dispatch({ type: "remove", index })}
      onPreset={(list, action) => editor.dispatch({ type: "preset", list, action })}
      onHoldDays={(days) => editor.dispatch({ type: "holdDays", days })}
      onSave={() => void editor.save()}
      onRevert={() => editor.dispatch({ type: "revert" })}
      onReload={() => void editor.read(false)}
      onRetry={() => void editor.restart()}
    />
  );
}
