// The first-Space window's second step: the name, (for Make my own) who can
// join, the template's channels and the optional icon. It is a real form, so
// Enter creates and an IME composition's Enter never does.

import { Globe2, Hash, MessageSquare, PenLine, UsersRound, Volume2 } from "lucide-react";
import type { RefObject } from "react";

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { isLocale, type Locale } from "../../../i18n/locale";
import { languageOptions } from "../../../i18n/languageOptions";
import { isImeKey } from "../../../shared/ui/composite/sendMorphModel";
import { HubSelect } from "../../../shared/ui/overlay/HubSelect";
import { HubChoiceCards } from "../../../shared/ui/primitive/HubChoiceCards";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import {
  SCOPED_ADMISSIONS,
  SPACE_NAME_MAX_BYTES,
  type CreateSpaceState,
} from "../../scopedSpaces/scopedCreateSpaceFlow";
import { ScopedSpaceIconPicker } from "../../scopedSpaces/ScopedSpaceIconPicker";

import type { SpaceTemplatePlan } from "../../spaceTemplates/format";
import type { FirstSpaceChoice } from "./firstRunModel";

const ADMISSION_ICON = { invite_only: PenLine, approval: UsersRound, open: Globe2 } as const;

export function FirstSpaceDetails({
  formId,
  choice,
  template,
  state,
  previewUrl,
  busy,
  nameRef,
  onNameChange,
  onTemplateLocaleChange,
  onAdmissionChange,
  onIconPick,
  onIconRemove,
  onCreate,
}: {
  formId: string;
  choice: FirstSpaceChoice | null;
  template: SpaceTemplatePlan | null;
  state: CreateSpaceState;
  previewUrl: string | null;
  busy: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  onNameChange(value: string): void;
  onTemplateLocaleChange(locale: Locale): void;
  onAdmissionChange(value: ScopedJoinPolicy): void;
  onIconPick(file: File): void;
  onIconRemove(): void;
  onCreate(): void;
}) {
  const { messages } = useI18n();
  const text = messages.firstSpace;
  const form = messages.createForms;
  const channels = template?.channels ?? [];
  const languageChoices = languageOptions(messages.settings).map((language) => ({
    value: language.locale,
    label: language.nativeName,
    description: language.translatedName,
  }));
  // Discord-style grouping: uncategorised channels first, then each category
  // in the template's own order. A template without categories keeps the
  // single flat list it had before.
  const groups: { category: string | null; channels: typeof channels }[] = [];
  const uncategorised = channels.filter((channel) => channel.category === null);
  if (uncategorised.length > 0) groups.push({ category: null, channels: uncategorised });
  for (const category of template?.categories ?? []) {
    const members = channels.filter((channel) => channel.category === category);
    if (members.length > 0) groups.push({ category, channels: members });
  }
  return (
    <form
      id={formId}
      noValidate
      data-scope="first-space"
      data-part="details"
      className="hub-has-scope hub-scope-first-space hub-has-part hub-part-details"
      onSubmit={(event) => {
        event.preventDefault();
        if (!busy) onCreate();
      }}
    >
      <HubField label={messages.scopedSpaces.spaceNameLabel} error={state.nameError} messageLines={1} required>
        <HubTextField
          ref={nameRef}
          value={state.name}
          maxLength={SPACE_NAME_MAX_BYTES}
          disabled={state.created !== null}
          onChange={(event) => onNameChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && isImeKey(event.nativeEvent)) event.preventDefault();
          }}
        />
      </HubField>
      {template !== null && (
        <div
          data-scope="first-space"
          data-part="template-language"
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-template-language"
        >
          <HubSelect
            label={text.templateLanguageLabel}
            value={template.locale}
            onValueChange={(value) => {
              if (isLocale(value)) onTemplateLocaleChange(value);
            }}
            options={languageChoices}
            placeholder={text.templateLanguageLabel}
            describedBy="first-space-template-language-hint"
            disabled={busy || state.created !== null}
            width="match"
          />
          <p
            id="first-space-template-language-hint"
            data-type="caption"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-template-language-hint"
          >
            {text.templateLanguageHint}
          </p>
        </div>
      )}
      {choice === "own" && (
        <HubChoiceCards
          variant="compact"
          legend={form.admissionLegend}
          value={state.admission}
          debounceMs={0}
          message={state.admissionError === null ? undefined : <span role="alert">{state.admissionError}</span>}
          onValueChange={(value) => {
            const next = SCOPED_ADMISSIONS.find((candidate) => candidate === value);
            if (next !== undefined) onAdmissionChange(next);
          }}
          options={SCOPED_ADMISSIONS.map((candidate) => {
            const Icon = ADMISSION_ICON[candidate];
            return {
              value: candidate,
              label: form.admissionLabel(candidate),
              description: form.admissionDescription(candidate),
              preview: <Icon aria-hidden="true" size={20} />,
            };
          })}
        />
      )}
      {channels.length > 0 && (
        <section data-scope="first-space" data-part="channels"
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channels"
        >
          <h3 data-type="row-title" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channels-title">
            {text.channelsHeading}
          </h3>
          {groups.map((group) => (
            <div
              key={group.category ?? "uncategorised"}
              data-scope="first-space"
              data-part="channel-group"
              className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel-group"
            >
              {group.category !== null && (
                <h4
                  data-type="caption"
                  data-scope="first-space"
                  data-part="channel-group-title"
                  className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel-group-title"
                >
                  {group.category}
                </h4>
              )}
              <ul data-scope="first-space" data-part="channel-list"
                className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel-list"
              >
                {group.channels.map((channel) => {
                  const Icon = channel.kind === "voice" ? Volume2 : channel.kind === "forum" ? MessageSquare : Hash;
                  return (
                    <li key={`${channel.kind}:${channel.name}`} data-type="caption"
                      data-scope="first-space" data-part="channel"
                      className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel"
                    >
                      <Icon aria-hidden="true" size={14} />
                      <span>{channel.name}</span>
                      {channel.readOnlyFor.length > 0 && <span data-type="meta">{text.channelReadOnly}</span>}
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </section>
      )}
      <HubField
        label={form.iconLabel}
        optionalLabel={messages.scopedSpaces.optional}
        description={form.iconHint}
        error={state.iconError}
        messageLines={2}
      >
        <ScopedSpaceIconPicker
          previewUrl={previewUrl}
          disabled={state.created?.iconSet === true}
          onPick={onIconPick}
          onRemove={onIconRemove}
        />
      </HubField>
    </form>
  );
}
