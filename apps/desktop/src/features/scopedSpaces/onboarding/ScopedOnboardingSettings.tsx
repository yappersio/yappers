// Space settings > Onboarding, for a `manage_space` holder (docs/design/space-onboarding.md): the
// welcome new members read, the rules they agree to and the questions whose answers give roles,
// edited as one draft and saved with Save. Turning it on asks people who join from now on; an
// edit asks nobody again unless "Ask everyone again" is on for that save. "Preview as a new
// member" runs the member's own steps in a dialog and writes nothing.
//
// The status and the Space's roles are read when the section opens and again whenever the Space
// changes; a draft with changes is kept, an untouched one follows the Space. An answer for an
// earlier Space never lands.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  scopedSetSpaceOnboarding,
  scopedSpaceOnboarding,
  type ScopedOnboardingDraft,
  type ScopedOnboardingStatus,
} from "../../../bridge/scopedOnboardingBridge";
import { scopedSpaceRoles, type ScopedRoleSummary } from "../../../bridge/scopedRolesBridge";
import type { ScopedSpaceAvatarSummary } from "../../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubDialog } from "../../../shared/ui/overlay/HubDialog";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../../shared/ui/primitive/HubCallout";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubInfoTip } from "../../../shared/ui/primitive/HubInfoTip";
import { HubSkeleton } from "../../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../../shared/ui/primitive/HubSwitch";
import { HubTextArea } from "../../../shared/ui/primitive/HubTextArea";
import { useSpaceInvalidation } from "../useSpaceInvalidation";

import { OnboardingQuestionsEditor, OnboardingRulesEditor } from "./OnboardingEditorLists";
import { SpaceOnboardingView } from "./SpaceOnboardingView";
import {
  draftOfOnboarding,
  emptyOnboardingDraft,
  errorAt,
  normalizeOnboardingDraft,
  roleOfferable,
  sameOnboardingDraft,
  validateOnboardingDraft,
} from "./onboardingModel";
import "./onboarding.css";

interface Loaded {
  status: ScopedOnboardingStatus;
  roles: ScopedRoleSummary[];
  /** The draft the Space holds now, what "unsaved changes" are measured against. */
  saved: ScopedOnboardingDraft;
}

export function ScopedOnboardingSettings({
  spaceId,
  spaceName,
  avatar,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
}) {
  const { messages } = useI18n();
  const text = messages.spaceOnboarding;
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [loadCode, setLoadCode] = useState<string | null>(null);
  const [draft, setDraft] = useState<ScopedOnboardingDraft>(emptyOnboardingDraft);
  const [showErrors, setShowErrors] = useState(false);
  const [saving, setSaving] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const generation = useRef(0);
  const root = useRef<HTMLDivElement | null>(null);

  const dirty = loaded !== null && !sameOnboardingDraft(draft, loaded.saved);
  const dirtyRef = useRef(false);
  dirtyRef.current = dirty;

  const load = useCallback(async () => {
    const current = generation.current + 1;
    generation.current = current;
    try {
      const [status, rolesResponse] = await Promise.all([scopedSpaceOnboarding(spaceId), scopedSpaceRoles(spaceId)]);
      if (generation.current !== current) return;
      const known = new Set(rolesResponse.roles.map((role) => role.roleId));
      const saved = draftOfOnboarding(status.onboarding, known);
      setLoaded({ status, roles: rolesResponse.roles, saved });
      setLoadCode(null);
      setDraft((before) => (dirtyRef.current ? before : saved));
    } catch (error) {
      if (generation.current === current) setLoadCode(commandErrorCode(error));
    }
  }, [spaceId]);

  useEffect(() => {
    setLoaded(null);
    setLoadCode(null);
    setDraft(emptyOnboardingDraft());
    setShowErrors(false);
    void load();
    return () => {
      generation.current += 1;
    };
  }, [load]);
  useSpaceInvalidation(spaceId, () => void load(), undefined, { spaceOnly: true });

  // A control the last change asked the focus for, once it has rendered.
  useEffect(() => {
    if (focusKey === null) return;
    root.current?.querySelector<HTMLElement>(`[data-onb-focus="${focusKey}"]`)?.focus();
    setFocusKey(null);
  }, [focusKey, draft]);

  const offerable = useMemo(
    () => new Set((loaded?.roles ?? []).filter((role) => roleOfferable(role.permissions)).map((role) => role.roleId)),
    [loaded],
  );
  const errors = useMemo(() => validateOnboardingDraft(draft, offerable), [draft, offerable]);

  async function save() {
    if (loaded === null || saving) return;
    if (errors.length > 0) {
      setShowErrors(true);
      // A role that members can no longer take is the warning to look at first.
      const blocked = errors.find((error) => error.code === "roleNotOfferable");
      const at = blocked === undefined ? null : /^questions\.(\d+)\.options\.(\d+)\.roles$/u.exec(blocked.path);
      if (at !== null) setFocusKey(`warn-${at[1]}-${at[2]}`);
      return;
    }
    setSaving(true);
    const normalized = normalizeOnboardingDraft(draft);
    try {
      await scopedSetSpaceOnboarding(spaceId, normalized);
    } catch (error) {
      setSaving(false);
      toast.show({
        tone: "danger",
        title: text.saveFailed(messages.scopedSpaces.errorMessage(commandErrorCode(error))),
      });
      return;
    }
    setSaving(false);
    setShowErrors(false);
    setDraft({ ...normalized, askEveryoneAgain: false });
    toast.show({ tone: "positive", title: text.saved, owner: "space-settings", dedupeKey: `onboarding:${spaceId}` });
    void load();
  }

  if (loadCode !== null && loaded === null) {
    return (
      <div data-scope="space-settings" data-part="section-body"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
      >
        <HubCallout
          tone="danger"
          actions={
            <HubButton type="button" variant="secondary" size="sm" onClick={() => void load()}>
              {text.retry}
            </HubButton>
          }
        >
          {text.loadFailed(messages.scopedSpaces.errorMessage(loadCode))}
        </HubCallout>
      </div>
    );
  }
  if (loaded === null) {
    return (
      <div data-scope="space-settings" data-part="section-body"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
      >
        <HubSkeleton shape="line" width="long" />
      </div>
    );
  }

  const preview = normalizeOnboardingDraft(draft);
  const welcomeError = showErrors ? errorAt(errors, "welcome") : null;
  return (
    <div
      ref={root}
      data-scope="space-settings"
      data-part="section-body"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
    >
      <HubSwitch
        checked={draft.enabled}
        label={
          <>
            {text.enableLabel}
            <HubInfoTip label={text.tipLabel} size="md">{text.tip}</HubInfoTip>
          </>
        }
        description={text.enableHint}
        onCheckedChange={(enabled) => setDraft((before) => ({ ...before, enabled }))}
      />
      <HubField
        label={text.welcomeLabel}
        error={welcomeError === null ? null : text.errors[welcomeError]}
      >
        <HubTextArea
          rowsMin={3}
          rowsMax={8}
          value={draft.welcome}
          placeholder={text.welcomePlaceholder}
          onChange={(event) => setDraft((before) => ({ ...before, welcome: event.target.value }))}
        />
      </HubField>
      <OnboardingRulesEditor
        draft={draft}
        errors={errors}
        showErrors={showErrors}
        onChange={setDraft}
        onFocusRequest={setFocusKey}
      />
      <OnboardingQuestionsEditor
        draft={draft}
        errors={errors}
        showErrors={showErrors}
        roles={loaded.roles}
        onChange={setDraft}
        onFocusRequest={setFocusKey}
      />
      {loaded.status.onboarding !== null && (
        <HubSwitch
          checked={draft.askEveryoneAgain}
          label={text.askAgainLabel}
          description={text.askAgainHint}
          onCheckedChange={(askEveryoneAgain) => setDraft((before) => ({ ...before, askEveryoneAgain }))}
        />
      )}
      <div className="space-onboarding-actions">
        <HubButton type="button" variant="secondary" size="sm" onClick={() => setPreviewOpen(true)}>
          {text.preview}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          size="sm"
          state={saving ? "busy" : "idle"}
          disabled={!dirty}
          onClick={() => void save()}
        >
          {text.save}
        </HubButton>
      </div>
      <HubDialog
        open={previewOpen}
        onClose={() => setPreviewOpen(false)}
        title={text.preview}
        closeLabel={messages.common.close}
        size="lg"
      >
        <SpaceOnboardingView
          spaceId={spaceId}
          spaceName={spaceName}
          avatar={avatar}
          content={preview}
          identity="preview"
          preview
          onFinish={() => {
            setPreviewOpen(false);
            return Promise.resolve({ ok: true });
          }}
        />
      </HubDialog>
    </div>
  );
}
