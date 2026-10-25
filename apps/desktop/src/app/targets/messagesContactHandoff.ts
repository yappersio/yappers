import type { NavigateFunction } from "react-router";
import { buildConversationRoute, productLocationState } from "../router/routeDescriptors";
/** Ordinary contact actions open the inbox. Workspace source actions are explicit. */
export function executeMessagesContactIntent(ownerAccountId: string, peerAccountId: string, navigate: NavigateFunction): "classic" {
  void navigate(buildConversationRoute(peerAccountId), { state: productLocationState(ownerAccountId) });
  return "classic";
}
