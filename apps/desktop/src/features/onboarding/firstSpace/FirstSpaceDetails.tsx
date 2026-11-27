// The first-Space window's second step: the name, (for Make my own) who can
// join, the template's channels and the optional icon. It is a real form, so
// Enter creates and an IME composition's Enter never does.

import { Eye, Globe2, Hash, PenLine, UsersRound, Volume2 } from "lucide-react";
import type { RefObject } from "react";

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { isImeKey } from "../../../shared/ui/composite/sendMorphModel";
import { HubChoiceCards } from "../../../shared/ui/primitive/HubChoiceCards";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import {
  SCOPED_ADMISSIONS,
  SPACE_NAME_MAX_BYTES,
  type CreateSpaceState,
} from "../../scopedSpaces/scopedCreateSpaceFlow";
import { ScopedSpaceIconPicker } from "../../scopedSpaces/ScopedSpaceIconPicker";

import {
  firstSpaceChannels,
  type FirstSpaceChoice,
  type FirstSpaceTemplate,
} from "./firstRunModel";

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
  onAdmissionChange,
  onIconPick,
  onIconRemove,
  onCreate,
}: {
  formId: string;
  choice: FirstSpaceChoice | null;
  template: FirstSpaceTemplate | null;
  state: CreateSpaceState;
  previewUrl: string | null;
  busy: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  onNameChange(value: string): void;
  onAdmissionChange(value: ScopedJoinPolicy): void;
  onIconPick(file: File): void;
  onIconRemove(): void;
  onCreate(): void;
}) {
  const { messages } = useI18n();
  const text = messages.firstSpace;
  const form = messages.createForms;
  const channels = template === null ? [] : firstSpaceChannels(template, messages);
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
          <ul data-scope="first-space" data-part="channel-list"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel-list"
          >
            {channels.map((channel) => {
              const Icon = channel.kind === "voice" ? Volume2 : channel.kind === "announcement" ? Eye : Hash;
              return (
                <li key={`${channel.kind}:${channel.name}`} data-type="caption"
                  data-scope="first-space" data-part="channel"
                  className="hub-has-scope hub-scope-first-space hub-has-part hub-part-channel"
                >
                  <Icon aria-hidden="true" size={14} />
                  <span>{channel.name}</span>
                  {channel.kind === "announcement" && <span data-type="meta">{text.channelReadOnly}</span>}
                </li>
              );
            })}
          </ul>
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
