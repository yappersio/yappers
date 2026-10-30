interface Reaction { emoji: string; count: number; reactedByMe: boolean }
/** Aggregate snapshots cannot name a reactor. Subtract our own vote to avoid self-notices. */
export function foreignReactionIncreases(before: readonly Reaction[] | undefined, after: readonly Reaction[]): string[] {
  if (!before) return [];
  const counts = new Map(before.map(reaction => [reaction.emoji, reaction.count - Number(reaction.reactedByMe)]));
  return after.filter(reaction => reaction.count - Number(reaction.reactedByMe) > (counts.get(reaction.emoji) ?? 0)).map(reaction => reaction.emoji);
}
