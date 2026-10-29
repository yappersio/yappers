import { takeRingNotification } from "./groupVoice";
import { useCameraJoin } from "../calls/cameraHooks";
import { toast } from "../../shared/ui/overlay/toast";
import { joinGroupConversationCall } from "./groupVoice";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useNavigate } from "react-router";
import { Phone, PhoneOff } from "lucide-react";
import { windowAttention } from "../../app/notifications/windowAttention";
import { createOsNotifier } from "../../app/notifications/osNotifier";
import { createAndroidOsNotifier } from "../../mobile/androidNotifications";
import { createDmCallRinger, incomingCallToast } from "../messages/calls/dmCallAlerts";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { soundPlayer } from "../../app/notifications/notificationSounds";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { productLocationState } from "../../app/router/routeDescriptors";
import { declineGroupCall } from "../../bridge/groupsBridge";
import { currentSessions } from "../../state/session/currentSession";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useChatPreferences } from "./chatPreferences";
import { useGroups, refreshGroups } from "./groupData";
import { useGroupsCopy } from "./groupsCopy";
import { useI18n } from "../../i18n/I18nProvider";

/** The existing sound loop follows each native ring episode. */
export function GroupCallNotice({ accountId }: { accountId: string }) {
  const session = useSyncExternalStore(currentSessions.subscribe, currentSessions.getSnapshot);
  const data = useGroups(accountId), copy = useGroupsCopy(), prefs = useChatPreferences(accountId);
  const voiceCopy = useI18n().messages.voice;
  const navigate = useNavigate();
  const notices = useSyncExternalStore(notificationPreferencesStore.subscribe,
    () => notificationPreferencesStore.getState().preferences);
  const dm = useSyncExternalStore(dmCallStore.subscribe, () => dmCallStore.getState().state.call);
  const voice = useSyncExternalStore(scopedVoiceStore.subscribe,
    () => scopedVoiceStore.getState().voice);
  const [now, setNow] = useState(() => Date.now()), [busy, setBusy] = useState(false);
  useEffect(() => { setBusy(false); }, [session?.epoch]);
  const ringing = data.groups.find(g => data.calls[g.groupId]?.ringing &&
    (data.calls[g.groupId].ringUntilMs ?? 0) > now && !g.archived &&
    !notices.doNotDisturb && !notices.mutedSpaces.includes(g.groupId) &&
    !prefs.muted.includes(`group:${g.groupId}`));
  const group = !session?.current() || session.accountId !== accountId || dm || voice?.channel
    ? null : ringing ?? null;
  const ringer = useMemo(() => createDmCallRinger({
    player: soundPlayer, preferences: () => notificationPreferencesStore.getState().preferences,
    experience: () => appliedAppearanceStore.getState().effective.experience,
    every: (tick, ms) => { const timer = setInterval(tick, ms); return () =>
      clearInterval(timer); },
  }), []);
  const notified = useRef(new Map<string, boolean>());
  const notifier = useMemo(() => isMobileRuntime()
    ? createAndroidOsNotifier() : createOsNotifier(), []);
  const deadline = group ? data.calls[group.groupId]?.ringUntilMs : null;
  const video = group !== null && data.calls[group.groupId]?.video === true;
  const cameraJoin = useCameraJoin(group?.canStream === true);
  useEffect(() => {
    if (!group || !incomingCallToast(notices, windowAttention.attended())) return;
    const key = `${accountId}:${group.groupId}:${deadline}`;
    if (!takeRingNotification(notified.current, key, video && notices.showContent)) return;
    notifier.show({ title: notices.showContent ? group.name : copy.incoming,
      body: notices.showContent && video ? copy.incomingVideo : copy.incoming,
      target: { kind: "channel", spaceId: group.groupId, channelId: group.textChannelId } });
  }, [group?.groupId, deadline, video, notices, notifier, copy.incoming, copy.incomingVideo]);
  useEffect(() => {
    ringer.follow(group ? "incoming" : null); return () => ringer.stop();
  }, [ringer, group?.groupId, notices.doNotDisturb, notices.sounds, notices.volume]);
  useEffect(() => {
    if (!deadline) return;
    const timer = setTimeout(() => { setNow(Date.now()); refreshGroups(); },
      Math.max(0, deadline - Date.now()) + 5);
    return () => clearTimeout(timer);
  }, [deadline]);
  useEffect(() => { setNow(Date.now()); }, [data.calls]);
  async function act(join: boolean, withCamera = false) {
    if (!group || busy) return;
    const captured = currentSessions.getSnapshot(); setBusy(true);
    try {
      if (join) {
        const joined = await joinGroupConversationCall(group, withCamera);
        if (!captured?.current()) return;
        if (!joined) { void toast.show({ tone: "warning", title: copy.failed }); return; }
        void navigate(`/messages/groups/${group.groupId}`,
          { state: productLocationState(accountId) });
      } else await declineGroupCall(group.groupId);
      refreshGroups();
    } catch {
      if (captured?.current()) void toast.show({ tone: "warning", title: copy.callBusy });
    } finally { if (captured?.current()) setBusy(false); }
  }
  if (!group) return null;
  const incoming = video ? copy.incomingVideo : copy.incoming;
  return <aside className="group-incoming-call" role="alert" aria-label={incoming}>
    <Phone aria-hidden="true" />
    <div><strong dir="auto">{group.name}</strong><span>{incoming}</span></div>
    <div className="group-call-accept-actions">
      <HubButton disabled={busy} icon={<PhoneOff size={16} />} onClick={() => void act(false)}>
        {copy.decline}</HubButton>
      <HubButton variant="primary" disabled={busy} onClick={() => void act(true)}>
        {video ? voiceCopy.joinVideo : copy.join}</HubButton>
      {cameraJoin && <HubButton disabled={busy} onClick={() => void act(true, true)}>
        {voiceCopy.joinWithCamera}</HubButton>}
    </div>
  </aside>;
}
