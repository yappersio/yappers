import type { NotificationEnvironment } from "./watcherContext";
import type { NotificationPreferences } from "./notificationPreferences";
import type { NotificationSounds } from "./notificationSounds";
import type { OsNotifier } from "./osNotifier";
import type { InboxKind } from "./inboxRegistry";
import { inboxCopy, inboxTitle } from "./inboxCopy";
import { registeredInboxContext } from "./inboxRegistry";
import { deliveredNotice } from "./notificationDeliveryPolicy";
import type { InboxDeliverySink } from "./inboxPublisher";
export const ordinaryInboxMessage = (kind: InboxKind) =>
  kind === "directMessage" || kind === "channelMessage";
export function createInboxDeliverySink(options: {
  current(): boolean;
  preferences(): NotificationPreferences;
  visualNotice(): void;
  locale(): string;
  environment: NotificationEnvironment;
  sounds: NotificationSounds;
  notifier: OsNotifier;
  mobile: boolean;
}): InboxDeliverySink {
  let recent: number[] = [];
  return (event, delivery, original) => {
    if (!options.current()) return;
    const preferences = options.preferences();
    if (preferences.doNotDisturb) return;
    options.visualNotice();
    if (delivery?.sound) options.sounds.play(delivery.sound);
    if (
      !preferences.desktop ||
      delivery?.toast === false ||
      (!ordinaryInboxMessage(event.kind) &&
        options.environment.windowFocused() &&
        !options.environment.appLocked())
    )
      return;
    const now = options.environment.now();
    recent = recent.filter((at) => now - at < 5000);
    if (recent.length >= 5) return;
    recent.push(now);
    const locale = options.locale();
    const source = event.source;
    const target =
      source.type === "channel"
        ? { kind: "channel" as const, spaceId: source.space, channelId: source.channel }
        : source.type === "direct" || source.type === "invite" || source.type === "call"
          ? { kind: "direct" as const, peerAccountId: source.peer }
          : source.type === "friend" || source.type === "buddy"
            ? { kind: "person" as const, accountId: source.peer }
            : undefined;
    const notice = !original
      ? {
          title: inboxTitle(
            event.kind,
            locale,
            event.actor || inboxCopy(locale).unknownActor,
            event.count,
          ),
          body: event.context || registeredInboxContext(event.kind, locale),
          target,
        }
      : original;
    options.notifier.show(
      deliveredNotice(
        {
          windowFocused: options.environment.windowFocused(),
          open: options.environment.openConversation(),
          locked: options.environment.appLocked(),
        },
        notice,
        options.environment.copy(),
        options.mobile,
      ),
    );
  };
}
