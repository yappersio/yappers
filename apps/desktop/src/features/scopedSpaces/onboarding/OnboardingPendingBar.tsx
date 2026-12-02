// The composer's place while the member owes the Space's onboarding (send pacing
// `onboardingPending`): no countdown, a line saying what to do, and the button that goes to the
// Space, where its steps take the stage.

import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../../app/router/routeDescriptors";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { useLocalAccountId } from "../useInviteFlow";

import "./onboarding.css";

export function OnboardingPendingBar({ spaceId, channelId }: { spaceId: string; channelId: string }) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const accountId = useLocalAccountId();
  return (
    <div data-scope="space-composer" data-part="root" data-read-only=""
      className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-root"
    >
      <div data-scope="space-composer" data-part="read-only" data-type="caption" role="status"
        className="hub-has-scope hub-scope-space-composer hub-has-part hub-part-read-only space-onboarding-pending"
      >
        <span>{messages.scopedSpaces.composerOnboardingPending}</span>
        <HubButton
          type="button"
          size="sm"
          variant="secondary"
          onClick={() => void navigate(buildSpaceChannelRoute(spaceId, channelId), { state: productLocationState(accountId) })}
        >
          {messages.spaceOnboarding.composerAction}
        </HubButton>
      </div>
    </div>
  );
}
