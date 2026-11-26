// The shared chrome every settings section places itself in (design-system
// 10.12.1): a page title and optional description, groups rendered as `HubSurface`s
// with a panel-title heading, rows in a label-left / control-right layout
// (the label column is 40% wide, stacking under 720px of the `hub-stage`
// container), an action bar, and the save bar for sections that save explicitly.

import { useEffect, useRef, type ReactNode } from "react";

import { uiSound } from "../../app/sounds/uiSounds";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout, type HubCalloutTone } from "../../shared/ui/primitive/HubCallout";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSurface } from "../../shared/ui/primitive/HubSurface";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileSettingsPage, MobileSettingsRow } from "../../mobile/MobileSettingsPage";
import { MobileSettingsGroup } from "../../mobile/MobileSettingsGroup";

export function SettingsPage({
  titleId,
  title,
  description,
  info,
  actions,
  children,
}: {
  titleId: string;
  title: string;
  description?: ReactNode;
  /** The title's (?) when it names one of our own terms (`HubTermTip`). */
  info?: ReactNode;
  /** The reserved action bar (a section's own buttons). */
  actions?: ReactNode;
  children: ReactNode;
}) {
  if (isMobileRuntime()) return <MobileSettingsPage titleId={titleId} title={title} description={description} info={info} actions={actions}>{children}</MobileSettingsPage>;
  return (
    <section
      className="settings-page hub-has-scope hub-scope-settings-page hub-has-part hub-part-root"
      data-scope="settings-page"
      data-part="root"
      aria-labelledby={titleId}
    >
      <header data-scope="settings-page" data-part="header"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-header"
      >
        <h2 id={titleId} data-type="page-title">
          {title}
          {info}
        </h2>
        {description !== undefined && <p data-scope="settings-page" data-part="description" data-type="body"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-description"
        >
          {description}
        </p>}
      </header>
      <div data-scope="settings-page" data-part="groups"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-groups"
      >
        {children}
      </div>
      {actions !== undefined && (
        <footer data-scope="settings-page" data-part="actions"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-actions"
        >
          {actions}
        </footer>
      )}
    </section>
  );
}

/**
 * A section-sized first load: three skeleton lines in the group's own column,
 * so the form replaces them without moving the page. The one status and the
 * hidden label come from `HubLoading`.
 */
export function SettingsLoading({ label }: { label: string }) {
  return (
    <HubLoading size="panel" label={label}>
      <span data-scope="settings-page" data-part="loading-skeleton"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading-skeleton"
      >
        <HubSkeleton width="long" />
        <HubSkeleton width="medium" />
        <HubSkeleton width="short" />
      </span>
    </HubLoading>
  );
}

/**
 * The save bar of a section that saves explicitly (Profile, Relays, Contribution), the last child
 * of its form. It shows only while the draft differs from what is saved (or a save runs): then it
 * says so, offers Discard and rides the bottom of the view.
 */
export function SettingsSaveBar({
  dirty,
  canSave = dirty,
  busy,
  label,
  icon,
  onDiscard,
  feedback = null,
}: {
  /** The draft differs from what is saved. */
  dirty: boolean;
  /** Save has something to do; by default only a changed draft. */
  canSave?: boolean;
  busy: boolean;
  label: string;
  icon: ReactNode;
  onDiscard(): void;
  /** A completed write's transient outcome; its id stays stable across locale changes. */
  feedback?: { id: string; tone: SettingsResultTone; message: string } | null;
}) {
  const { messages } = useI18n();
  const seenFeedback = useRef(feedback?.id ?? null);
  useEffect(() => {
    const id = feedback?.id ?? null;
    if (id === seenFeedback.current) return;
    seenFeedback.current = id;
    if (feedback === null) return;
    toast.show({
      tone: feedback.tone === "success" ? "positive" :
        feedback.tone === "error" ? "danger" : "warning",
      title: feedback.message,
      owner: "settings-save",
    });
  }, [feedback]);
  // Nothing to save: no bar at all (a lone, disabled Save sat between the page's panels).
  if (!dirty && !busy) return null;
  return (
    <footer data-scope="settings-page" data-part="actions" data-dirty={dirty ? "" : undefined}
      role={dirty ? "region" : undefined}
      aria-label={dirty ? messages.settings.unsavedChanges : undefined}
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-actions"
    >
      {dirty && (
        <p data-scope="settings-page" data-part="unsaved-note" data-type="body"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-unsaved-note"
        >
          {messages.settings.unsavedChanges}
        </p>
      )}
      {dirty && (
        <HubButton type="button" variant="ghost" disabled={busy} onClick={onDiscard}>
          {messages.settings.discardChanges}
        </HubButton>
      )}
      <HubButton variant="primary" type="submit" state={Boolean(busy) ? "busy" : "idle"} disabled={!canSave} icon={icon}>
        {label}
      </HubButton>
    </footer>
  );
}

export function SettingsGroup({
  title,
  info,
  description,
  footer,
  children,
  className,
}: {
  /**
   * Omit when the group's one control already names itself visibly (a
   * `HubRadioGroup`'s `legend`, a `HubField`'s `label`): a second, identical
   * heading right above it would be a duplicated, not a described, name.
   */
  title?: string;
  /** The title's (?) when it names one of our own terms (`HubTermTip`). */
  info?: ReactNode;
  description?: ReactNode;
  footer?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  if (isMobileRuntime()) return <MobileSettingsGroup title={title} info={info} description={description} footer={footer} className={className}>{children}</MobileSettingsGroup>;
  return (
    <HubSurface
      as="section"
      material="raised"
      className={["settings-group", className].filter(Boolean).join(" ")}
      aria-label={title}
      header={
        title === undefined ? undefined : (
          <h3 data-scope="settings-page" data-part="panel-title" data-type="panel-title"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-panel-title"
          >
            {title}
            {info}
          </h3>
        )
      }
      footer={footer}
    >
      {description !== undefined && (
        <p data-scope="settings-page" data-part="group-description" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-group-description"
        >
          {description}
        </p>
      )}
      <div data-scope="settings-page" data-part="rows"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-rows"
      >
        {children}
      </div>
    </HubSurface>
  );
}

export function SettingsRow({
  label,
  info,
  htmlFor,
  description,
  wide = false,
  children,
}: {
  label: ReactNode;
  /** The label's (?) when it names one of our own terms (`HubTermTip`); it sits outside the label. */
  info?: ReactNode;
  /** The id of the row's one focusable control; omit for a control that names itself (a group of radios). */
  htmlFor?: string;
  description?: ReactNode;
  /**
   * The control needs the row's whole width on a phone (a segmented control, a slider, a text
   * field, a preview): there it always sits under its label, by design, never by length.
   */
  wide?: boolean;
  children: ReactNode;
}) {
  if (isMobileRuntime()) {
    return (
      <MobileSettingsRow label={label} info={info} htmlFor={htmlFor} description={description} wide={wide}>
        {children}
      </MobileSettingsRow>
    );
  }
  return (
    <div data-scope="settings-page" data-part="row"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-row"
    >
      <div data-scope="settings-page" data-part="row-label"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-row-label"
      >
        <span data-scope="settings-page" data-part="row-heading"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-row-heading"
        >
          {htmlFor === undefined ? (
            <span data-type="row-title">{label}</span>
          ) : (
            <label htmlFor={htmlFor} data-type="row-title">
              {label}
            </label>
          )}
          {info}
        </span>
        {description !== undefined && (
          <p data-scope="settings-page" data-part="row-description" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-row-description"
          >
            {description}
          </p>
        )}
      </div>
      <div data-scope="settings-page" data-part="row-control"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-row-control"
      >
        {children}
      </div>
    </div>
  );
}

export type SettingsResultTone = "success" | "warning" | "error";

const RESULT_TONE: Record<SettingsResultTone, HubCalloutTone> = {
  success: "positive",
  warning: "warning",
  error: "danger",
};

/** An outcome in a settings card, in the app's one notice (`HubCallout`, #134). */
export function SettingsResult({
  tone,
  icon,
  children,
}: {
  tone: SettingsResultTone;
  icon?: ReactNode;
  children: ReactNode;
}) {
  // A saved setting is heard once, as its confirmation appears.
  useEffect(() => {
    if (tone === "success") uiSound("successToast");
  }, [tone]);
  return (
    <HubCallout tone={RESULT_TONE[tone]} icon={icon} role={tone === "error" ? "alert" : "status"}
      data-settings-result={tone}
    >
      {children}
    </HubCallout>
  );
}
