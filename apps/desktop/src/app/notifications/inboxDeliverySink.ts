import type { NotificationEnvironment } from "./watcherContext";
import type { NotificationPreferences } from "./notificationPreferences";
import type { NotificationSounds } from "./notificationSounds";
import type { OsNotifier } from "./osNotifier";
import { notificationCopy } from "./notificationText";
import type { InboxItem } from "./inboxModel";
import { isChannelOpen, isDirectOpen } from "./openConversation";
import { shownThread } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { inboxCopy, inboxTitle } from "./inboxCopy";
import { deliveredNotice } from "./notificationDeliveryPolicy";
import type { InboxDeliverySink } from "./inboxPublisher";
import { logShown, logSuppressed } from "./notificationGateLog";
import { preferredLocale } from "../../i18n/locale";
function viewingDestination(event: InboxItem, environment: NotificationEnvironment): boolean {
  if (!environment.windowFocused() || environment.appLocked()) return false;
  const source = event.source,
    open = environment.openConversation();
  if (source.type === "channel") return isChannelOpen(open, source.space, source.channel);
  if (source.type === "thread") {
    const shown = shownThread();
    return shown?.spaceId === source.space && shown.anchor === source.thread;
  }
  if (source.type === "direct" || source.type === "invite" || source.type === "call")
    return isDirectOpen(open, source.peer);
  const route =
    source.type === "status"
      ? source.route
      : source.type === "ownJoin" && source.verdict === "declined"
        ? "/spaces"
        : source.type === "join" || source.type === "ownJoin"
          ? `/spaces/${source.space}`
          : "/people";
  const pathname = environment.pathname?.();
  return pathname === route || pathname?.startsWith(`${route}/`) === true;
}
export function createInboxDeliverySink(options: {
  accountId: string;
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
    if (!options.current()) return logSuppressed(event.kind, "not_current");
    const preferences = options.preferences();
    if (preferences.doNotDisturb) return logSuppressed(event.kind, "do_not_disturb");
    options.visualNotice();
    if (delivery?.sound) options.sounds.play(delivery.sound);
    if (!preferences.desktop) return logSuppressed(event.kind, "notifications_off");
    if (delivery === null || delivery?.toast === false)
      return logSuppressed(event.kind, "no_toast");
    if (viewingDestination(event, options.environment))
      return logSuppressed(event.kind, "viewing");
    const now = options.environment.now();
    recent = recent.filter((at) => now - at < 5000);
    if (recent.length >= 5) return logSuppressed(event.kind, "rate_limited");
    recent.push(now);
    logShown(event.kind);
    const locale = preferredLocale([options.locale()]);
    const source = event.source;
    const target =
      source.type === "channel"
        ? { kind: "channel" as const, spaceId: source.space, channelId: source.channel }
        : source.type === "thread"
          ? { kind: "channel" as const, spaceId: source.space, channelId: source.channel, thread: source.thread }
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
            event.actor || notificationCopy(locale).unknownActor,
            event.count,
            source.type === "call" && source.video,
          ),
          body: event.context || (
            event.kind === "buddyPicked" ? inboxCopy(locale).buddyNotificationBody : ""
          ),
          target,
        }
      : original;
    const shown = deliveredNotice(
        {
          windowFocused: options.environment.windowFocused(),
          open: options.environment.openConversation(),
          locked: options.environment.appLocked(),
        },
        notice,
        options.environment.copy(),
        options.mobile,
      );
    options.notifier.show(
      options.accountId && !options.mobile && target && target.kind !== "person"
        ? { ...shown, history: { accountId: options.accountId, target } }
        : shown,
    );
  };
}
