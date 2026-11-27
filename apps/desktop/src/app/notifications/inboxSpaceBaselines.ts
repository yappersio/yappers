import type {
  ScopedQueryEntry,
  ScopedSpaceQueryState,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";

interface SpaceBaselines {
  ownNames: Map<string, string>;
  rolesSeen: Map<string, string>;
  voiceSeen: Map<string, Set<string>>;
  cursors: Record<string, string | null>;
}

/** A channel list with rows to trust: a refetch keeps its rows, a failed first load has none. */
export function channelListKnown(entry: Extract<ScopedQueryEntry, { kind: "channels" }>) {
  return entry.status === "error"
    ? entry.channels.length > 0
    : entry.status !== "idle" && entry.status !== "loading";
}

/** The cached Space sources the inbox may read now: readable Spaces, visible channels. */
export function readableInboxSpaceSources(
  query: Pick<ScopedSpaceQueryState, "accountId" | "entries">,
  accountId: string,
) {
  const current = query.accountId === accountId;
  const cached = current ? Object.values(query.entries) : [];
  const list = current ? query.entries[SCOPED_SPACE_LIST_KEY] : undefined;
  const known = list?.kind === "spaceList" ? list : undefined;
  const summaries = new Map(known?.spaces.map((space) => [space.spaceId, space]));
  const canReadSpace = (spaceId: string) => {
    const space = summaries.get(spaceId);
    return current && (space ? space.isMember && !space.archived : known?.status !== "ready");
  };
  const visibleChannels = new Map(cached.flatMap((entry) =>
    entry.kind === "channels" && channelListKnown(entry)
      ? [[entry.spaceId, new Set(entry.channels.map((channel) => channel.channelId))] as const]
      : [],
  ));
  const visible = (entry: ScopedQueryEntry) =>
    !("channelId" in entry) || (visibleChannels.get(entry.spaceId)?.has(entry.channelId) ?? true);
  const readable = (entry: ScopedQueryEntry) =>
    !("spaceId" in entry) || (canReadSpace(entry.spaceId) && visible(entry));
  const entries = cached.filter(readable), dropped = cached.filter((entry) => !readable(entry));
  const voices = new Set<string>(), channels = new Set<string>();
  for (const entry of entries) {
    if (entry.kind === "voiceParticipants") voices.add(`${entry.spaceId}/${entry.channelId}`);
    if (entry.kind === "messages") channels.add(`${entry.spaceId}/${entry.channelId}`);
    if (entry.kind === "channels") {
      for (const channel of entry.channels) {
        if (channel.channelType === "text" || channel.channelType === "forum") channels.add(`${entry.spaceId}/${channel.channelId}`);
      }
    }
  }
  return { entries, dropped, voices, channels, canReadSpace };
}

/**
 * Voice and cursor baselines share the lifetime of their readable sources. Own names and roles
 * (one per Space, bounded by the Space cap) outlive cache eviction and go only with the Space.
 */
export function pruneInboxSpaceBaselines(
  readable: ReturnType<typeof readableInboxSpaceSources>,
  baselines: SpaceBaselines,
  changed: WeakSet<object>,
) {
  // A dropped members or voice entry is read again when it returns, which sets a new baseline;
  // otherwise the next role change or voice join would only set it, silently.
  for (const entry of readable.dropped) {
    if (entry.kind !== "members" && entry.kind !== "voiceParticipants") continue;
    changed.delete(entry);
    changed.delete(entry.kind === "members" ? entry.members : entry.participants);
  }
  for (const map of [baselines.ownNames, baselines.rolesSeen]) {
    for (const space of map.keys()) if (!readable.canReadSpace(space)) map.delete(space);
  }
  for (const key of baselines.voiceSeen.keys()) {
    if (!readable.voices.has(key)) baselines.voiceSeen.delete(key);
  }
  for (const key of Object.keys(baselines.cursors)) {
    if (!readable.channels.has(key)) delete baselines.cursors[key];
  }
}
