// Space template bridge (`space_template_commands.rs`,
// `state/scoped_space_templates.rs`): fetch a shared template through the
// host's safe link fetcher, and build a Space from a plan through the same
// blueprint applier as the Discord import. The renderer owns the file parser;
// this layer only carries the already-normalized plan.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertScopedId,
  exactKeys,
  record,
} from "./scopedValidation";

import type { SpaceTemplatePlan } from "../features/spaceTemplates/format";

export interface SpaceTemplateMissing {
  part: string;
  name: string | null;
  code: string;
}

export interface SpaceTemplateCreated {
  spaceId: string;
  missing: SpaceTemplateMissing[];
}

export interface SpaceTemplateLinkFetch {
  host: string;
  text: string;
}

function parseCreated(value: unknown): SpaceTemplateCreated {
  const response = record(value, "Space template created");
  exactKeys(response, ["spaceId", "missing"], "Space template created");
  assertScopedId(response.spaceId, "Space template spaceId");
  return {
    spaceId: response.spaceId,
    missing: array(response.missing, "Space template missing").map((item) => {
      const missing = record(item, "Space template missing part");
      exactKeys(missing, ["part", "name", "code"], "Space template missing part");
      if (typeof missing.part !== "string" || missing.part.length === 0) {
        throw new Error("Space template missing part is invalid");
      }
      if (missing.name !== null && typeof missing.name !== "string") {
        throw new Error("Space template missing name is invalid");
      }
      if (typeof missing.code !== "string" || missing.code.length === 0) {
        throw new Error("Space template missing code is invalid");
      }
      return { part: missing.part, name: missing.name, code: missing.code };
    }),
  };
}

function parseLinkFetch(value: unknown): SpaceTemplateLinkFetch {
  const response = record(value, "Space template link");
  exactKeys(response, ["host", "text"], "Space template link");
  if (typeof response.host !== "string" || typeof response.text !== "string") {
    throw new Error("Space template link is invalid");
  }
  return { host: response.host, text: response.text };
}

/** Builds the plan as a new Space; the renderer applies the rest. */
export async function scopedCreateSpaceFromTemplatePlan(
  plan: SpaceTemplatePlan,
): Promise<SpaceTemplateCreated> {
  return invoke<unknown>("scoped_create_space_from_template_plan", {
    plan: {
      name: plan.name,
      roles: plan.roles,
      categories: plan.categories,
      channels: plan.channels.map((channel) => ({
        name: channel.name,
        kind: channel.kind,
        category: channel.category,
        topic: channel.topic,
        readOnlyFor: channel.readOnlyFor,
        writers: channel.writers,
        privateTo: channel.privateTo,
      })),
    },
  }).then(parseCreated);
}

/** Fetches the JSON a GitHub path or https link names; never called in the webview's origin directly. */
export async function spaceTemplateLinkFetch(link: string): Promise<SpaceTemplateLinkFetch> {
  return invoke<unknown>("space_template_link_fetch", { link }).then(parseLinkFetch);
}
