// Pure decisions for the import dialog: what a pasted value means, and the
// counts its preview shows. Kept out of the component so the closed cases --
// an embedded link, a host to fetch, an invalid value -- are a table the
// tests walk.

import type { SpaceTemplatePlan } from "./format";
import {
  decodeSpaceTemplateLink,
  isSpaceTemplateLink,
  spaceTemplateLinkHost,
} from "./serializeSpaceTemplate";

export type SpaceTemplateInputPlan =
  | { kind: "embedded"; text: string }
  | { kind: "fetch"; host: string }
  | { kind: "invalid" };

/** What "Preview" does with a pasted value, without touching the network. */
export function spaceTemplateInputPlan(value: string): SpaceTemplateInputPlan {
  const link = value.trim();
  if (link.length === 0) return { kind: "invalid" };
  if (isSpaceTemplateLink(link)) {
    const text = decodeSpaceTemplateLink(link);
    return text === null ? { kind: "invalid" } : { kind: "embedded", text };
  }
  const host = spaceTemplateLinkHost(link);
  return host === "" ? { kind: "invalid" } : { kind: "fetch", host };
}

export interface SpaceTemplateCounts {
  channels: number;
  categories: number;
  roles: number;
  text: number;
  voice: number;
  forum: number;
}

/** The numbers the preview lines state, from the validated plan. */
export function spaceTemplateCounts(plan: SpaceTemplatePlan): SpaceTemplateCounts {
  return {
    channels: plan.channels.length,
    categories: plan.categories.length,
    roles: plan.roles.length,
    text: plan.channels.filter((channel) => channel.kind === "text").length,
    voice: plan.channels.filter((channel) => channel.kind === "voice").length,
    forum: plan.channels.filter((channel) => channel.kind === "forum").length,
  };
}
