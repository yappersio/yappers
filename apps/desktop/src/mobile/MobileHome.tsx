import { ChevronRight, UserPlus, Users } from "lucide-react";
import { useNavigate } from "react-router";
import { productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { useI18n } from "../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../state/utility/utilityStore";
import "./MobileLanding.css";

/** Home's shortcuts dispatch the same feature intents as the Dock and People. */
export function MobileHome({ accountId, canAddFriend }: { accountId: string; canAddFriend: boolean }) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  return <div className="mobile-home-actions">
    <HubButton className="mobile-home-spaces" variant="quiet" icon={<Users size={20} />} trailing={<ChevronRight size={20} />} onClick={() => void navigate(productRoutePaths.spaces, { state: productLocationState(accountId) })}>{messages.shell.routes.spaces}</HubButton>
    <div className="mobile-home-friends">
      <HubButton variant="quiet" icon={<Users size={20} />} trailing={<ChevronRight size={20} />} onClick={() => void navigate(productRoutePaths.people, { state: productLocationState(accountId) })}>{messages.people.accepted}</HubButton>
      <HubIconButton label={messages.people.addFriend} icon={<UserPlus size={20} />} disabled={!canAddFriend} data-focus-origin="add-person-trigger"
        onClick={() => void openModal({ kind: "friend-request", target: { accountId }, origin: "add-person-trigger" })} />
    </div>
  </div>;
}
