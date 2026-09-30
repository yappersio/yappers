import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import {
  byRole,
  countRole,
  isChecked,
  parseMarkup,
  textContent,
  type MarkupNode,
} from "../../test/markup";
import { DEFAULT_LINK_POLICY, linkPolicyStore } from "../messageBody/linkPolicyStore";

import { LinkPreviewsView, SettingsLinkPreviewsGroup } from "./SettingsLinkPreviewsGroup";

/** What the container hands the controls, and what the store says it reads. */
const seen = vi.hoisted(() => ({
  previews: true,
  trusted: [] as string[],
  onPreviewsChange: null as ((next: boolean) => void) | null,
  onUntrust: null as ((host: string) => void) | null,
}));

vi.mock("../messageBody/linkPolicyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../messageBody/linkPolicyStore")>()),
  usePreviewsEnabled: () => seen.previews,
  useTrustedHosts: () => seen.trusted,
}));

vi.mock("../../shared/ui/primitive/HubSwitch", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../shared/ui/primitive/HubSwitch")>();
  return {
    ...original,
    HubSwitch: (props: ComponentProps<typeof original.HubSwitch>) => {
      seen.onPreviewsChange = props.onCheckedChange ?? null;
      return <original.HubSwitch {...props} />;
    },
  };
});

vi.mock("../../shared/ui/primitive/HubButton", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../shared/ui/primitive/HubButton")>();
  return {
    ...original,
    HubIconButton: (props: ComponentProps<typeof original.HubIconButton>) => {
      if (props.label === "Stop trusting docs.example.com") {
        seen.onUntrust = () => props.onClick?.({} as never);
      }
      return <original.HubIconButton {...props} />;
    },
  };
});

const ACCOUNT_ID = "a".repeat(64);
const OTHER_ACCOUNT_ID = "b".repeat(64);

function drawView(
  props: Partial<ComponentProps<typeof LinkPreviewsView>> = {},
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <LinkPreviewsView
        previews
        trusted={[]}
        onPreviewsChange={() => {}}
        onUntrust={() => {}}
        {...props}
      />
    </I18nProvider>,
  );
}

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html));
  return found;
}

describe("the link previews group", () => {
  it("is a device group with the previews switch, as it is set", () => {
    const html = drawView();
    expect(html).toContain("Link previews");
    expect(html).toContain("Kept on this device.");
    expect(isChecked(html, "Show link previews and embeds")).toBe(true);
    expect(isChecked(drawView({ previews: false }), "Show link previews and embeds")).toBe(false);
  });

  it("says what a preview tells the other side: the reader's IP address", () => {
    const html = drawView();
    expect(html).toContain("which then sees your IP address");
    expect(html).toContain("Images, videos and Space invitations show under a message.");
  });

  it("says no site is trusted yet, with nothing to remove", () => {
    const html = drawView();
    expect(html).toContain("No trusted sites yet.");
    expect(all(html, (node) => node.tag === "ul")).toHaveLength(0);
    expect(byRole(html, "button")).toBeNull();
  });

  it("lists each trusted site with a button that stops trusting it", () => {
    const html = drawView({ trusted: ["docs.example.com", "xn--bcher-kva.example"] });
    expect(html).toContain("Links to these sites open without asking.");
    expect(html).not.toContain("No trusted sites yet.");
    expect(countRole(html, "listitem")).toBe(2);
    expect(byRole(html, "list", "Trusted sites")).not.toBeNull();
    const first = byRole(html, "button", "Stop trusting docs.example.com");
    const second = byRole(html, "button", "Stop trusting xn--bcher-kva.example");
    expect(first).not.toBeNull();
    expect(second).not.toBeNull();
    const hosts = all(html, (node) => node.tag === "span" && node.attrs["dir"] === "ltr");
    expect(hosts.map((host) => textContent(host))).toEqual([
      "docs.example.com",
      "xn--bcher-kva.example",
    ]);
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = drawView({ trusted: ["docs.example.com"] }, "tr");
    const previews =
      "Ba\u{11f}lant\u{131} \u{f6}nizlemelerini ve g\u{f6}m\u{fc}l\u{fc} i\u{e7}erikleri g\u{f6}ster";
    expect(isChecked(html, previews)).toBe(true);
    expect(html).not.toContain("Show link previews");
    const untrust = "docs.example.com sitesine g\u{fc}venmeyi b\u{131}rak";
    expect(byRole(html, "button", untrust)).not.toBeNull();
  });
});

describe("the group on this device", () => {
  afterEach(() => {
    seen.previews = true;
    seen.trusted = [];
    seen.onPreviewsChange = null;
    seen.onUntrust = null;
    linkPolicyStore.setState({ policy: DEFAULT_LINK_POLICY, saveFailed: false });
  });

  function drawGroup(): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SettingsLinkPreviewsGroup accountId={ACCOUNT_ID} />
      </I18nProvider>,
    );
  }

  it("shows what the store holds for this account", () => {
    seen.previews = false;
    seen.trusted = ["docs.example.com"];
    const html = drawGroup();
    expect(isChecked(html, "Show link previews and embeds")).toBe(false);
    expect(byRole(html, "button", "Stop trusting docs.example.com")).not.toBeNull();
  });

  it("turns previews off and on at once for the whole device", () => {
    drawGroup();
    seen.onPreviewsChange?.(false);
    expect(linkPolicyStore.getState().policy.previews).toBe(false);
    seen.onPreviewsChange?.(true);
    expect(linkPolicyStore.getState().policy.previews).toBe(true);
  });

  it("takes trust back for this account only, so the next link from that site asks again", () => {
    linkPolicyStore.getState().trustHost(ACCOUNT_ID, "docs.example.com");
    linkPolicyStore.getState().trustHost(OTHER_ACCOUNT_ID, "docs.example.com");
    seen.trusted = ["docs.example.com"];
    drawGroup();
    seen.onUntrust?.("docs.example.com");
    expect(linkPolicyStore.getState().policy.trusted[ACCOUNT_ID]).toBeUndefined();
    const { trusted } = linkPolicyStore.getState().policy;
    expect(trusted[OTHER_ACCOUNT_ID]).toEqual(["docs.example.com"]);
  });
});
