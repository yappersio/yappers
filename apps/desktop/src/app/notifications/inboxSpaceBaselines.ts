import type { ScopedSpaceQueryState } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";

interface SpaceBaselines {
  ownNames: Map<string, string>;
  rolesSeen: Map<string, string>;
  voiceSeen: Map<string, Set<string>>;
  cursors: Record<string, string | null>;
}

/** Baselines share the lifetime of their cached sources, never historical visits. */
export function pruneInboxSpaceBaselines(
  query: Pick<ScopedSpaceQueryState, "accountId" | "entries">,
  accountId: string,
  baselines: SpaceBaselines,
) {
  const cached = query.accountId === accountId ? Object.values(query.entries) : [];
  const list = query.accountId === accountId ? query.entries[SCOPED_SPACE_LIST_KEY] : undefined;
  const known = list?.kind === "spaceList" ? list : undefined;
  const summaries = new Map(known?.spaces.map((space) => [space.spaceId, space]));
  const canReadSpace = (spaceId: string) => {
    const space = summaries.get(spaceId);
    return space ? space.isMember && !space.archived : known?.status !== "ready";
  };
  const visibleChannels = new Map(cached.flatMap((entry) =>
    entry.kind === "channels" && entry.status !== "idle" && entry.status !== "loading"
      ? [[entry.spaceId, new Set(entry.channels.map((channel) => channel.channelId))] as const]
      : [],
  ));
  const entries = cached.filter((entry) => {
    if (!("spaceId" in entry)) return true;
    if (!canReadSpace(entry.spaceId)) return false;
    return !("channelId" in entry) ||
      (visibleChannels.get(entry.spaceId)?.has(entry.channelId) ?? true);
  });
  const members = new Set<string>(), voices = new Set<string>(), channels = new Set<string>();
  for (const entry of entries) {
    if (entry.kind === "members") members.add(entry.spaceId);
    if (entry.kind === "voiceParticipants") voices.add(`${entry.spaceId}/${entry.channelId}`);
    if (entry.kind === "messages") channels.add(`${entry.spaceId}/${entry.channelId}`);
    if (entry.kind === "channels") {
      for (const channel of entry.channels) {
        if (channel.channelType === "text") channels.add(`${entry.spaceId}/${channel.channelId}`);
      }
    }
  }
  for (const map of [baselines.ownNames, baselines.rolesSeen]) {
    for (const space of map.keys()) if (!members.has(space)) map.delete(space);
  }
  for (const key of baselines.voiceSeen.keys()) {
    if (!voices.has(key)) baselines.voiceSeen.delete(key);
  }
  for (const key of Object.keys(baselines.cursors)) {
    if (!channels.has(key)) delete baselines.cursors[key];
  }
  return { entries, channels, canReadSpace };
}
