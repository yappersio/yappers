// The Space's AutoMod rules (2026-11-27), beside the word filter: the link filter and its domain
// list, the mention limit, the repeat and rate thresholds, and the roles exempt beside the owner
// and Admins. Nothing is saved until Save: the draft is the editor's, the saved rule is the
// Space's, and every bound is on screen before the save, not after a refusal.

import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import {
  scopedAutomod,
  scopedSetAutomod,
  SCOPED_AUTOMOD_MAX_DOMAINS,
  SCOPED_AUTOMOD_MAX_EXEMPT_ROLES,
  SCOPED_AUTOMOD_MAX_MENTIONS,
  SCOPED_AUTOMOD_MAX_RATE,
  SCOPED_AUTOMOD_MAX_REPEAT,
  SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS,
  type ScopedAutoMod,
  type ScopedAutoModAction,
  type ScopedAutoModLinkMode,
  type ScopedAutoModRule,
} from "../../bridge/scopedAutoModBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import {
  addDomains,
  domainProblem,
  removeDomain,
  ruleOf,
  ruleValid,
  sameRule,
  withExemptRole,
} from "./autoModModel";
import { useSpaceInvalidation } from "./useSpaceInvalidation";

const MODES: readonly ScopedAutoModLinkMode[] = ["off", "blockAll", "allow", "block"];
const ACTIONS: readonly ScopedAutoModAction[] = ["hold", "block"];

export interface AutoModRole {
  roleId: string;
  name: string;
}

export interface AutoModEditorViewProps {
  state: "loading" | "ready" | "error";
  errorCode: string | null;
  saved: ScopedAutoMod | null;
  draft: ScopedAutoModRule | null;
  domainInput: string;
  domainProblemLine: string | null;
  changedElsewhere: boolean;
  saving: boolean;
  outcome: "saved" | "unchanged" | "failed" | null;
  roles: readonly AutoModRole[];
  onDomainInput(text: string): void;
  onAddDomain(): void;
  onRemoveDomain(domain: string): void;
  onMode(mode: ScopedAutoModLinkMode): void;
  onLinkAction(action: ScopedAutoModAction): void;
  onLinkExemptRole(roleId: string | null): void;
  onMentionLimit(limit: number): void;
  onMentionAction(action: ScopedAutoModAction): void;
  onRepeatCount(count: number): void;
  onRepeatWindow(seconds: number): void;
  onRateCount(count: number): void;
  onExemptRole(roleId: string, exempt: boolean): void;
  onSave(): void;
  onRevert(): void;
  onReload(): void;
  onRetry(): void;
}

export function ScopedAutoModEditorView({
  state,
  errorCode,
  saved,
  draft,
  domainInput,
  domainProblemLine,
  changedElsewhere,
  saving,
  outcome,
  roles,
  onDomainInput,
  onAddDomain,
  onRemoveDomain,
  onMode,
  onLinkAction,
  onLinkExemptRole,
  onMentionLimit,
  onMentionAction,
  onRepeatCount,
  onRepeatWindow,
  onRateCount,
  onExemptRole,
  onSave,
  onRevert,
  onReload,
  onRetry,
}: AutoModEditorViewProps) {
  const { localeTag, messages } = useI18n();
  const decimalSeparator = new Intl.NumberFormat(localeTag).formatToParts(1.1)
    .find((part) => part.type === "decimal")?.value === "," ? "," : ".";
  const text = messages.autoMod.section;
  const errors = messages.scopedSpaces;
  if (state === "loading") {
    return (
      <div data-scope="automod" data-part="loading" role="status" aria-label={text.loading}
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-loading"
      >
        <HubSkeleton shape="line" width="long" />
        <HubSkeleton shape="line" width="medium" />
      </div>
    );
  }
  if (state === "error" || saved === null || draft === null) {
    return (
      <HubEmptyState
        kind="error"
        title={text.loadFailedTitle}
        description={errors.errorMessage(errorCode)}
        actions={
          <HubButton type="button" variant="secondary" size="sm" onClick={onRetry}>
            {errors.retry}
          </HubButton>
        }
      />
    );
  }
  if (!saved.canModerate) {
    return (
      <p data-scope="automod" data-part="lead" data-type="caption" role="status"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
      >
        {text.noPermission}
      </p>
    );
  }
  const modeOptions: SelectOption[] = MODES.map((mode) => ({ value: mode, label: text.modes[mode] }));
  const actionOptions = ACTIONS.map((action) => ({ value: action, label: text.actions[action] }));
  const roleOptions: SelectOption[] = [
    { value: "", label: text.noRole },
    ...roles.map((role) => ({ value: role.roleId, label: role.name })),
  ];
  const dirty = !sameRule(draft, ruleOf(saved));
  const canSave = dirty && !saving && ruleValid(draft);
  return (
    <div data-scope="automod" data-part="editor"
      className="hub-has-scope hub-scope-automod hub-has-part hub-part-editor"
    >
      <p data-scope="automod" data-part="lead" data-type="caption"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
      >
        {text.lead}
      </p>

      <section data-scope="automod" data-part="group" data-group="links"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-group"
      >
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {text.linkTitle}
        </h5>
        <p data-scope="automod" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
        >
          {text.linkLead}
        </p>
        <HubSelect
          label={text.linkModeLabel}
          value={draft.linkMode}
          options={modeOptions}
          placeholder={text.modes[draft.linkMode]}
          onValueChange={(value) => {
            const mode = MODES.find((candidate) => candidate === value);
            if (mode !== undefined) onMode(mode);
          }}
        />
        <HubSegmented
          label={text.linkActionLabel}
          options={actionOptions}
          value={draft.linkAction}
          onValueChange={(value) => {
            const action = ACTIONS.find((candidate) => candidate === value);
            if (action !== undefined) onLinkAction(action);
          }}
        />
        <form noValidate onSubmit={(event) => { event.preventDefault(); onAddDomain(); }}>
          <HubField label={text.domainsLabel} description={text.domainsHint} error={domainProblemLine} messageLines={2}>
            <HubTextField
              value={domainInput}
              placeholder={text.domainsPlaceholder}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => onDomainInput(event.target.value)}
            />
          </HubField>
          <HubButton type="submit" variant="secondary" size="sm">
            {text.addDomain}
          </HubButton>
        </form>
        <ul data-scope="automod" data-part="chips"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-chips"
        >
          {draft.linkDomains.map((domain) => (
            <li key={domain} data-scope="automod" data-part="chip"
              className="hub-has-scope hub-scope-automod hub-has-part hub-part-chip"
            >
              <span data-scope="automod" data-part="chip-text" data-type="body"
                className="hub-has-scope hub-scope-automod hub-has-part hub-part-chip-text"
              >
                {domain}
              </span>
              <HubIconButton
                label={text.removeDomain(domain)}
                size="sm"
                icon={<CloseIcon aria-hidden="true" size={12} />}
                onClick={() => onRemoveDomain(domain)}
              />
            </li>
          ))}
        </ul>
        {draft.linkDomains.length === 0 && (
          <p data-scope="automod" data-part="empty" data-type="caption"
            className="hub-has-scope hub-scope-automod hub-has-part hub-part-empty"
          >
            {text.noDomains}
          </p>
        )}
        <HubSelect
          label={text.linkExemptRoleLabel}
          value={draft.linkExemptRole ?? ""}
          options={roleOptions}
          placeholder={text.noRole}
          onValueChange={(value) => onLinkExemptRole(value === "" ? null : value)}
        />
        <p data-scope="automod" data-part="field-hint" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-field-hint"
        >
          {text.linkExemptRoleHint}
        </p>
      </section>

      <section data-scope="automod" data-part="group" data-group="mentions"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-group"
      >
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {text.mentionTitle}
        </h5>
        <p data-scope="automod" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
        >
          {text.mentionLead}
        </p>
        <HubField label={text.mentionLimitLabel} description={text.mentionLimitHint} messageLines={2}>
          <HubNumberField
            value={draft.mentionLimit}
            min={0}
            max={SCOPED_AUTOMOD_MAX_MENTIONS}
            unit={text.mentionLimitUnit}
            rangeMessage={text.mentionLimitHint}
            decrementLabel={text.mentionLimitLabel}
            incrementLabel={text.mentionLimitLabel}
            decimalSeparator={decimalSeparator}
            onCommit={onMentionLimit}
          />
        </HubField>
        <HubSegmented
          label={text.linkActionLabel}
          options={actionOptions}
          value={draft.mentionAction}
          onValueChange={(value) => {
            const action = ACTIONS.find((candidate) => candidate === value);
            if (action !== undefined) onMentionAction(action);
          }}
        />
      </section>

      <section data-scope="automod" data-part="group" data-group="repeat"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-group"
      >
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {text.repeatTitle}
        </h5>
        <p data-scope="automod" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
        >
          {text.repeatLead}
        </p>
        <HubField label={text.repeatCountLabel} description={text.repeatCountHint} messageLines={2}>
          <HubNumberField
            value={draft.repeatCount}
            min={0}
            max={SCOPED_AUTOMOD_MAX_REPEAT}
            rangeMessage={text.repeatCountHint}
            decrementLabel={text.repeatCountLabel}
            incrementLabel={text.repeatCountLabel}
            decimalSeparator={decimalSeparator}
            onCommit={onRepeatCount}
          />
        </HubField>
        <HubField label={text.repeatWindowLabel} messageLines={1}>
          <HubNumberField
            value={draft.repeatWindowSeconds}
            min={0}
            max={SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS}
            unit={text.repeatWindowUnit}
            rangeMessage={text.repeatWindowUnit}
            decrementLabel={text.repeatWindowLabel}
            incrementLabel={text.repeatWindowLabel}
            decimalSeparator={decimalSeparator}
            onCommit={onRepeatWindow}
          />
        </HubField>
      </section>

      <section data-scope="automod" data-part="group" data-group="rate"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-group"
      >
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {text.rateTitle}
        </h5>
        <p data-scope="automod" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
        >
          {text.rateLead}
        </p>
        <HubField label={text.rateCountLabel} description={text.rateCountHint} messageLines={2}>
          <HubNumberField
            value={draft.rateCount}
            min={0}
            max={SCOPED_AUTOMOD_MAX_RATE}
            rangeMessage={text.rateCountHint}
            decrementLabel={text.rateCountLabel}
            incrementLabel={text.rateCountLabel}
            decimalSeparator={decimalSeparator}
            onCommit={onRateCount}
          />
        </HubField>
      </section>

      <section data-scope="automod" data-part="group" data-group="exempt"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-group"
      >
        <h5 data-scope="automod" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-group-title"
        >
          {text.exemptTitle}
        </h5>
        <p data-scope="automod" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-automod hub-has-part hub-part-lead"
        >
          {text.exemptLead}
        </p>
        <HubField label={text.exemptRolesLabel} description={text.exemptRolesHint} messageLines={1}>
          <div data-scope="automod" data-part="roles"
            className="hub-has-scope hub-scope-automod hub-has-part hub-part-roles"
          >
            {roles.length === 0 && <p data-type="caption">{text.noExemptRoles}</p>}
            {roles.map((role) => (
              <HubCheckbox
                key={role.roleId}
                label={role.name}
                checked={draft.exemptRoles.includes(role.roleId)}
                onCheckedChange={(checked) => onExemptRole(role.roleId, checked === true)}
              />
            ))}
          </div>
        </HubField>
      </section>

      {changedElsewhere && (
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

      <p data-scope="automod" data-part="limits" data-type="caption" data-numeric=""
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-limits"
      >
        {text.limits(
          draft.linkDomains.length,
          SCOPED_AUTOMOD_MAX_DOMAINS,
          draft.exemptRoles.length,
          SCOPED_AUTOMOD_MAX_EXEMPT_ROLES,
        )}
      </p>
      <div data-scope="automod" data-part="actions"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-actions"
      >
        <HubButton
          type="button"
          variant="primary"
          size="sm"
          state={saving ? "busy" : "idle"}
          disabled={!canSave}
          onClick={onSave}
        >
          {text.save}
        </HubButton>
        <HubButton type="button" variant="ghost" size="sm" disabled={!dirty || saving} onClick={onRevert}>
          {text.revert}
        </HubButton>
      </div>
      <p data-scope="automod" data-part="outcome" data-type="caption" data-tone="danger" role="alert"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-outcome"
      >
        {outcome === "failed" ? `${text.saveFailed} ${errors.errorMessage(errorCode)}` : null}
        {outcome === "saved" ? text.saved : null}
        {outcome === "unchanged" ? text.nothingChanged : null}
      </p>
      <p data-scope="automod" data-part="honesty" data-type="caption"
        className="hub-has-scope hub-scope-automod hub-has-part hub-part-honesty"
      >
        {text.honesty}
      </p>
    </div>
  );
}

/** The editor on a Space: reads its rule, follows its changes, saves the draft. */
export function ScopedAutoModEditor({
  spaceId,
  roles,
}: {
  spaceId: string;
  roles: readonly AutoModRole[];
}) {
  const { messages } = useI18n();
  const text = messages.autoMod.section;
  const [phase, setPhase] = useState<"loading" | "ready" | "error">("loading");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [saved, setSaved] = useState<ScopedAutoMod | null>(null);
  const [draft, setDraft] = useState<ScopedAutoModRule | null>(null);
  const [domainInput, setDomainInput] = useState("");
  const [domainFailure, setDomainFailure] = useState<string | null>(null);
  const [changedElsewhere, setChangedElsewhere] = useState(false);
  const [saving, setSaving] = useState(false);
  const [outcome, setOutcome] = useState<"saved" | "unchanged" | "failed" | null>(null);
  const savedRef = useRef<ScopedAutoMod | null>(null);
  const draftRef = useRef<ScopedAutoModRule | null>(null);
  draftRef.current = draft;

  const adopt = (automod: ScopedAutoMod) => {
    savedRef.current = automod;
    setSaved(automod);
    setDraft(ruleOf(automod));
    setPhase("ready");
    setErrorCode(null);
    setChangedElsewhere(false);
  };

  const read = async (silent: boolean) => {
    try {
      const automod = await scopedAutomod(spaceId);
      if (silent) {
        const savedBefore = savedRef.current;
        // Nothing the moderator saved changed: keep the draft untouched.
        if (savedBefore !== null && sameRule(ruleOf(automod), ruleOf(savedBefore))) return;
        const draft = draftRef.current;
        const edited = draft !== null && savedBefore !== null && !sameRule(draft, ruleOf(savedBefore));
        savedRef.current = automod;
        setSaved(automod);
        // A real saved change under unsaved edits: warn and keep the draft.
        if (edited && draft !== null && !sameRule(draft, ruleOf(automod))) {
          setChangedElsewhere(true);
          return;
        }
        setDraft(ruleOf(automod));
        setPhase("ready");
        setErrorCode(null);
        setChangedElsewhere(false);
        return;
      }
      adopt(automod);
    } catch (error) {
      if (!silent) {
        setPhase("error");
        setErrorCode(commandErrorCode(error));
      }
    }
  };

  useEffect(() => {
    let live = true;
    void scopedAutomod(spaceId)
      .then((automod) => {
        if (live) adopt(automod);
      })
      .catch((error: unknown) => {
        if (!live) return;
        setPhase("error");
        setErrorCode(commandErrorCode(error));
      });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [spaceId]);

  // AutoMod writes are Space-scope changes; messages in its channels are not.
  useSpaceInvalidation(spaceId, () => void read(true), undefined, { spaceOnly: true });

  const edit = (change: (rule: ScopedAutoModRule) => ScopedAutoModRule) => {
    setDraft((current) => current === null ? current : change(current));
    setOutcome(null);
  };

  const add = () => {
    const current = draft;
    if (current === null) return;
    const problem = domainProblem(domainInput, current);
    if (problem !== null) {
      setDomainFailure(text.domainProblem);
      return;
    }
    const result = addDomains(current, domainInput);
    setDraft(result.rule);
    setDomainInput(result.failures.map((failure) => failure.label).join(", "));
    setDomainFailure(result.failures.length > 0 ? text.domainProblem : null);
    setOutcome(null);
  };

  const save = async () => {
    if (saving || draft === null || saved === null || !ruleValid(draft) || sameRule(draft, ruleOf(saved))) {
      return;
    }
    setSaving(true);
    setOutcome(null);
    try {
      const write = await scopedSetAutomod(spaceId, draft);
      savedRef.current = { ...draft, canModerate: saved.canModerate };
      setSaved(savedRef.current);
      setOutcome(write.operationIds.length > 0 ? "saved" : "unchanged");
    } catch (error) {
      setErrorCode(commandErrorCode(error));
      setOutcome("failed");
    } finally {
      setSaving(false);
    }
  };

  const domainProblemLine =
    domainFailure ??
    (domainInput.trim().length === 0 || draft === null
      ? null
      : domainProblem(domainInput, draft) !== null
        ? text.domainProblem
        : null);

  return (
    <ScopedAutoModEditorView
      state={phase}
      errorCode={errorCode}
      saved={saved}
      draft={draft}
      domainInput={domainInput}
      domainProblemLine={domainProblemLine}
      changedElsewhere={changedElsewhere}
      saving={saving}
      outcome={outcome}
      roles={roles}
      onDomainInput={(value) => { setDomainInput(value); setDomainFailure(null); }}
      onAddDomain={add}
      onRemoveDomain={(domain) => edit((rule) => removeDomain(rule, domain))}
      onMode={(mode) => edit((rule) => ({ ...rule, linkMode: mode }))}
      onLinkAction={(action) => edit((rule) => ({ ...rule, linkAction: action }))}
      onLinkExemptRole={(roleId) => edit((rule) => ({ ...rule, linkExemptRole: roleId }))}
      onMentionLimit={(limit) => edit((rule) => ({ ...rule, mentionLimit: limit }))}
      onMentionAction={(action) => edit((rule) => ({ ...rule, mentionAction: action }))}
      onRepeatCount={(count) => edit((rule) => ({ ...rule, repeatCount: count }))}
      onRepeatWindow={(seconds) => edit((rule) => ({ ...rule, repeatWindowSeconds: seconds }))}
      onRateCount={(count) => edit((rule) => ({ ...rule, rateCount: count }))}
      onExemptRole={(roleId, exempt) => edit((rule) => withExemptRole(rule, roleId, exempt))}
      onSave={() => void save()}
      onRevert={() => { setDraft(saved === null ? null : ruleOf(saved)); setOutcome(null); }}
      onReload={() => void read(false)}
      onRetry={() => void read(false)}
    />
  );
}


