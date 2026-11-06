import { setFriendRequestPrefill } from "../../app/open-intents/friendRequestPrefill";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";

/**
 * Opens the add-person flow from any trigger (People, the Chats "+"). A request carries the
 * sender's profile name, so without a profile the tap says so and offers the profile editor
 * instead of doing nothing (owner's iPhone pass, item 1: the phone's button was silently disabled).
 * `code`, typed before the flow opened (the empty friends list's field), fills its field.
 */
export function useAddPerson(accountId: string): (code?: string) => void {
  const { messages } = useI18n();
  const openModal = useUtilityStore((state) => state.openModal);
  const hasProfile = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready" &&
    state.loadState.snapshot.account.profile !== null);
  return (code = "") => {
    if (hasProfile) {
      if (code !== "") setFriendRequestPrefill(accountId, code);
      void openModal({ kind: "friend-request", target: { accountId }, origin: "add-person-trigger" });
      return;
    }
    toast.show({
      tone: "info",
      title: messages.home.setUpProfileTitle,
      description: messages.people.profileRequiredForRequest,
      dedupeKey: "add-person-profile-required",
      action: {
        label: messages.profile.editProfile,
        onAction: () => void openModal({ kind: "profile-edit", target: { accountId }, origin: "profile-trigger" }),
      },
    });
  };
}
