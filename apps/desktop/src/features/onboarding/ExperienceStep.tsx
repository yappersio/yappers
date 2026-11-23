// "Pick your experience" (design-system 10.13.1), the first step of every
// onboarding start: the `lg` card with the wordmark, the title (capped at
// 40 px), the subtitle, P1A's picker in its onboarding variant (the six
// compact cards and the scheme row) and Continue. A card previews its look
// on the whole stage through the picker; Continue, and Enter on a card,
// commit the picker's choice through its handle (10.12.3.1), which also
// turns a preview still in its debounce or its switch into the committed
// one. The step is local state of the onboarding route: it changes no
// backend state.

import { useId, useRef, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { ExperiencePicker, type ExperiencePickerHandle } from "../../shared/theme/ExperiencePicker";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { OnboardingCard } from "./OnboardingCard";
import { OnboardingLanguagePicker } from "./OnboardingLanguagePicker";

/** A picker card's own radio, where Enter continues (the picker keeps arrows, Space and clicks). */
const CARD_INPUT = '[data-scope="choice-cards"][data-part="item-input"]';

export function ExperienceStep({ onContinue, back }: {
  onContinue(): void;
  /** `Back to {label}` when this empty account was added from another one. */
  back?: { label: string; onBack(): void };
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const picker = useRef<ExperiencePickerHandle>(null);
  const titleId = useId();

  const commit = () => {
    // The choice is stored when its switch applies (at once if it already has); that switch
    // settles on its own, and the rollback of the unmounting picker spares it.
    void picker.current?.commit();
    onContinue();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Enter" || event.repeat || event.nativeEvent.isComposing) return;
    if (!(event.target instanceof HTMLElement) || !event.target.matches(CARD_INPUT)) return;
    event.preventDefault();
    commit();
  };

  return (
    <OnboardingCard
      size="lg"
      step="experience"
      wordmark
      title={copy.experienceTitle}
      titleId={titleId}
      titleRole="display"
      lead={<p>{copy.experienceSubtitle}</p>}
      back={back === undefined ? undefined : { label: back.label, onBack: back.onBack }}
      onKeyDown={onKeyDown}
      feedbackLines={0}
      actions={
        <HubButton variant="primary" size="lg" onClick={commit}>
          {copy.continue}
        </HubButton>
      }
    >
      <OnboardingLanguagePicker />
      <ExperiencePicker ref={picker} variant="onboarding" labelledBy={titleId} />
    </OnboardingCard>
  );
}
