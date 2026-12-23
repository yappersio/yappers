// The Spaces route's two dialogs (decision 2026-09-30): the switcher's create button reaches the
// first-Space window and its join button Join a Space, and neither ever opens the other's. The
// dialogs are replaced by markers that say whether they are open, and with which link.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { parseMarkup, type MarkupNode } from "../../test/markup";

import { SpacesDialogsHost, type SpacesDialogs } from "./SpacesDialogsHost";

vi.mock("../onboarding/firstSpace/FirstSpaceDialog", async () => {
  const { createElement } = await import("react");
  return {
    FirstSpaceDialog: ({ open }: { open: boolean }) =>
      createElement("i", { "data-dialog": "create", "data-open": String(open) }),
  };
});

vi.mock("./ScopedJoinWithLinkDialog", async () => {
  const { createElement } = await import("react");
  return {
    ScopedJoinWithLinkDialog: ({ open, prefill }: { open: boolean; prefill: string }) =>
      createElement("i", { "data-dialog": "join", "data-open": String(open), "data-prefill": prefill }),
  };
});

vi.mock("../spaceTemplates/ImportSpaceTemplateDialog", async () => {
  const { createElement } = await import("react");
  return {
    ImportSpaceTemplateDialog: ({ open }: { open: boolean }) =>
      createElement("i", { "data-dialog": "template-import", "data-open": String(open) }),
  };
});

vi.mock("./DiscordTemplateImportDialog", async () => {
  const { createElement } = await import("react");
  return {
    DiscordTemplateImportDialog: ({ open }: { open: boolean }) =>
      createElement("i", { "data-dialog": "discord-import", "data-open": String(open) }),
  };
});

/** The dialogs' markers, by dialog. */
function render(dialogs: Pick<SpacesDialogs, "open" | "prefill">): Record<"create" | "join", MarkupNode> {
  const host = {
    ...dialogs,
    prefillHistory: null,
    show: () => undefined,
    close: () => undefined,
  };
  const html = renderToStaticMarkup(<SpacesDialogsHost accountId="account-a" dialogs={host} />);
  const root = parseMarkup(html);
  const marker = (dialog: string) => {
    const found = root.children.filter((node) => node.attrs["data-dialog"] === dialog);
    expect(found).toHaveLength(1);
    return found[0];
  };
  return { create: marker("create"), join: marker("join") };
}

describe("the Spaces route's dialogs", () => {
  it("open the first-Space window for the create intent and leave Join a Space shut", () => {
    const { create, join } = render({ open: "create", prefill: "" });
    expect(create.attrs["data-open"]).toBe("true");
    expect(join.attrs["data-open"]).toBe("false");
  });

  it("open Join a Space for the join intent, with its link, and leave the create window shut", () => {
    const { create, join } = render({ open: "join", prefill: "7K2P-9QXM" });
    expect(join.attrs["data-open"]).toBe("true");
    expect(join.attrs["data-prefill"]).toBe("7K2P-9QXM");
    expect(create.attrs["data-open"]).toBe("false");
  });

  it("keep both shut until an intent arrives", () => {
    const { create, join } = render({ open: null, prefill: "" });
    expect(create.attrs["data-open"]).toBe("false");
    expect(join.attrs["data-open"]).toBe("false");
  });
});
