import type { AppSnapshot } from "../../bridge/backend";
import type { InboxEvent } from "./inboxModel";
import type { InboxKind } from "./inboxRegistry";
import { inboxChangeSuppressed as suppressed } from "../../state/inboxLocalChanges";
export type ReadyInboxAccount = Extract<AppSnapshot["account"], { state: "ready" }>;
export interface InboxSourceContacts {
  names: ReadonlyMap<string, string>;
  friends: ReadonlySet<string>;
}
export interface InboxSourceContext {
  accountId: string;
  startedAt: number;
  active(): boolean;
  changed: WeakSet<object>;
  schedule(): void;
  view?: () => { pathname: string; attended: boolean };
  emit(event: InboxEvent, quiet?: boolean): void;
  allowed(kind: InboxKind): boolean;
  spaceName(space: string): string;
}

export function suppressedInboxEvent(event: InboxEvent, accountId: string): boolean {
  if (event.kind === "deviceAdded" || event.kind === "deviceRemoved") return suppressed(event.id);
  const route = event.source.type === "status" ? event.source.route : "";
  const space = route.split("/")[2] ?? event.id.split(":")[1];
  return event.kind === "spaceRemoved"
    ? suppressed(`spaceRemoved:${event.id.split(":")[1]}`)
    : event.kind === "roleChanged" &&
        (suppressed(`roleChanged:${space}:${accountId}`) ||
          suppressed(`permissionsEdited:${space}`) ||
          suppressed(`ownershipTransferred:${space}`));
}
