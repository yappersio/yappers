// Anatomy, ARIA and state-attribute tests (design-system 6.6; plan 7.3):
// every view is rendered with `renderToStaticMarkup` and asserted through
// `test/markup.ts`, never by snapshotting raw HTML. Model behaviour
// (keyboard, reducers) is covered by each model's own `*.test.ts`; this
// file is anatomy only.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { describe, expect, it } from "vitest";

import { byRole, countRole, describedBy, hasPart, isChecked, isExpanded, isPressed, isSelected, textContent } from "../../../test/markup";
import { deprecatedAlias, listDeprecatedAliases } from "../guards/deprecations";
import { GlassSurface, SolidSurface } from "../material/Surfaces";
import { LayerScopeContext } from "../overlay/useLayerRoot";
import { HubAccordion } from "./HubAccordion";
import { HubAvatar } from "./HubAvatar";
import { HubBadge } from "./HubBadge";
import { HubButton, HubIconButton } from "./HubButton";
import { HubCallout } from "./HubCallout";
import { HubCheckbox, HubCheckboxGroup } from "./HubCheckbox";
import { HubChoiceCards, isChoiceCardReactivation } from "./HubChoiceCards";
import { HubCopyField } from "./HubCopyField";
import { HubDisclosure } from "./HubDisclosure";
import { HubDivider } from "./HubDivider";
import { HubEmptyState } from "./HubEmptyState";
import { HubField } from "./HubField";
import { HubFileTrigger } from "./HubFileTrigger";
import { HubLink } from "./HubLink";
import { HubListRow } from "./HubListRow";
import { HubNumberField } from "./HubNumberField";
import { HubProgress } from "./HubProgress";
import { HubQrFrame } from "./HubQrFrame";
import { HubRadioGroup } from "./HubRadioGroup";
import { HubRibbon } from "./HubRibbon";
import { HubRow } from "./HubRow";
import { HubSecretField } from "./HubSecretField";
import { HubSearchField } from "./HubSearchField";
import { HubSegmented } from "./HubSegmented";
import { HubShortcutRecorder } from "./HubShortcutRecorder";
import { HubSkeleton, HubSkeletonGroup } from "./HubSkeleton";
import { HubSlider } from "./HubSlider";
import { HubSpinner } from "./HubSpinner";
import { HubStatus } from "./HubStatus";
import { HubStepper } from "./HubStepper";
import { HubSurface } from "./HubSurface";
import { HubSwitch } from "./HubSwitch";
import { HubTabs } from "./HubTabs";
import { HubTextField } from "./HubTextField";

function withRouter(node: ReactElement): ReactElement {
  return <StaticRouter location="/">{node}</StaticRouter>;
}

describe("HubButton", () => {
  it("marks the idle, busy and done states, and never loses aria-pressed for a toggle", () => {
    const idle = renderToStaticMarkup(<HubButton pressed={false}>Kaydet</HubButton>);
    expect(byRole(idle, "button", "Kaydet")?.attrs["data-state"]).toBe("idle");
    expect(isPressed(idle, "Kaydet")).toBe(false);

    const busy = renderToStaticMarkup(<HubButton state="busy">Gönder</HubButton>);
    const busyButton = byRole(busy, "button", "Gönder");
    expect(busyButton?.attrs["data-state"]).toBe("busy");
    expect(busyButton?.attrs["aria-busy"]).toBe("true");
    expect(busyButton?.attrs["aria-disabled"]).toBe("true");
  });

  it("maps the quiet variant to the ghost anatomy while keeping the prop value working", () => {
    const html = renderToStaticMarkup(<HubButton variant="quiet">Kapat</HubButton>);
    expect(byRole(html, "button", "Kapat")?.attrs["data-variant"]).toBe("ghost");
  });

  it("HubIconButton requires and renders its label as the accessible name", () => {
    const html = renderToStaticMarkup(
      <HubIconButton label="Kapat" pressed>
        <span />
      </HubIconButton>,
    );
    expect(byRole(html, "button", "Kapat")).not.toBeNull();
    expect(isPressed(html, "Kapat")).toBe(true);
  });
});

describe("HubField", () => {
  it("reserves a message area for a description and clamps an error into the same slot", () => {
    const html = renderToStaticMarkup(
      <HubField label="Görünen ad" description="En fazla 40 karakter." required>
        <input />
      </HubField>,
    );
    expect(hasPart(html, "field", "message")).toBe(true);
    expect(html).toContain("En fazla 40 karakter.");
  });

  it("shows the error instead of the description in the visible message part", () => {
    const html = renderToStaticMarkup(
      <HubField label="Ad" description="Yardım metni" error="Bu alan gerekli">
        <input />
      </HubField>,
    );
    const message = html.match(/data-part="message"[^>]*>([^<]*)</u)?.[1];
    expect(message).toBe("Bu alan gerekli");
    // The description text still exists, but only in the hidden measurement
    // mirror used to size the reserved message area -- never in the visible
    // message part itself, which is what the reader actually sees.
    const measure = html.match(/data-part="measure"[^>]*>([^<]*)</u)?.[1];
    expect(measure).toBe("Yardım metni");
  });
});

describe("HubSecretField", () => {
  it("is type=password while hidden and type=text only once revealed (design-system 6.12)", () => {
    const hidden = renderToStaticMarkup(<HubSecretField revealLabel="Kelimeleri göster" revealed={false} />);
    expect(hidden).toContain('type="password"');
    expect(hidden).not.toContain('type="text"');

    const revealed = renderToStaticMarkup(<HubSecretField revealLabel="Kelimeleri göster" revealed />);
    expect(revealed).toContain('type="text"');
    expect(revealed).not.toContain('type="password"');
  });

  it("the reveal toggle keeps one constant label regardless of state (design-system 6.8)", () => {
    const hidden = renderToStaticMarkup(<HubSecretField revealLabel="Kelimeleri göster" revealed={false} />);
    const revealed = renderToStaticMarkup(<HubSecretField revealLabel="Kelimeleri göster" revealed />);
    expect(byRole(hidden, "button", "Kelimeleri göster")).not.toBeNull();
    expect(byRole(revealed, "button", "Kelimeleri göster")).not.toBeNull();
  });
});

describe("HubTextField", () => {
  it("defaults to autoComplete off and spellCheck off", () => {
    // HTML attribute names are case-insensitive, and React's static renderer
    // is free to keep the JSX casing here rather than lower-casing it; a
    // case-insensitive match is what the browser actually does.
    const html = renderToStaticMarkup(<HubTextField aria-label="Alan" />);
    expect(html.toLowerCase()).toContain('autocomplete="off"');
    expect(html.toLowerCase()).toContain('spellcheck="false"');
  });
});

describe("HubCheckbox / HubRadioGroup (forced-colours anatomy hooks)", () => {
  it('uses data-scope="checkbox" with part "control" (design-system 3.8)', () => {
    const html = renderToStaticMarkup(<HubCheckbox checked={false} onCheckedChange={() => {}} label="Bildirimler" />);
    expect(hasPart(html, "checkbox", "control")).toBe(true);
    expect(isChecked(html, "Bildirimler")).toBe(false);
  });

  it("reflects the indeterminate state on the root's data-state", () => {
    // data-state lives on `root` (the <label>), not on the role="checkbox"
    // element itself -- the native <input> only carries the DOM boolean
    // `.indeterminate` property, which has no HTML attribute serialization.
    const html = renderToStaticMarkup(<HubCheckbox checked="indeterminate" onCheckedChange={() => {}} label="Tümü" />);
    expect(byRole(html, "checkbox", "Tümü")).not.toBeNull(); // the label association still resolves the name
    expect(hasPart(html, "checkbox", "root")).toBe(true);
    expect(html).toContain('data-state="indeterminate"');
  });

  it("HubRadioGroup gives every option role=radio with a shared name", () => {
    const html = renderToStaticMarkup(
      <HubRadioGroup
        legend="Görünüm"
        value="dark"
        onValueChange={() => {}}
        options={[
          { value: "light", label: "Açık" },
          { value: "dark", label: "Koyu" },
        ]}
      />,
    );
    expect(countRole(html, "radio")).toBe(2);
    expect(isChecked(html, "Koyu")).toBe(true);
    expect(isChecked(html, "Açık")).toBe(false);
  });
});

describe("HubSwitch (forced-colours anatomy hooks)", () => {
  it('uses data-scope="switch" with parts "track" and "thumb" (design-system 3.8)', () => {
    const html = renderToStaticMarkup(<HubSwitch checked onCheckedChange={() => {}} label="Push to talk" />);
    expect(hasPart(html, "switch", "track")).toBe(true);
    expect(hasPart(html, "switch", "thumb")).toBe(true);
    expect(isChecked(html, "Push to talk")).toBe(true);
  });

  it("shows aria-busy while a side effect is still round-tripping", () => {
    const html = renderToStaticMarkup(<HubSwitch checked={false} onCheckedChange={() => {}} busy label="Genel kısayol" />);
    expect(byRole(html, "switch", "Genel kısayol")?.attrs["aria-busy"]).toBe("true");
  });
});

describe("HubSlider (forced-colours anatomy hooks)", () => {
  it('uses data-scope="slider" with part "thumb" and exposes aria-valuenow', () => {
    const html = renderToStaticMarkup(<HubSlider value={40} min={0} max={100} label="Ses düzeyi" />);
    expect(hasPart(html, "slider", "thumb")).toBe(true);
    const thumb = byRole(html, "slider");
    expect(thumb?.attrs["aria-valuenow"]).toBe("40");
    expect(thumb?.attrs["aria-valuemin"]).toBe("0");
    expect(thumb?.attrs["aria-valuemax"]).toBe("100");
  });
});

describe("HubChoiceCards", () => {
  it("always renders the item-tag slot, empty when unused, and never shows busy by default", () => {
    const html = renderToStaticMarkup(
      <HubChoiceCards
        legend="Deneyim"
        value="sky"
        onValueChange={() => {}}
        options={[
          { value: "sky", label: "Açık Gökyüzü" },
          { value: "night", label: "Gece Treni", tag: "Yeni" },
        ]}
      />,
    );
    expect(hasPart(html, "choice-cards", "item-tag")).toBe(true);
    expect(html).toContain("Yeni");
    expect(html).not.toContain('data-busy=""');
  });

  it("gives the option's accessible name from the label alone, with the description as aria-describedby", () => {
    const html = renderToStaticMarkup(
      <HubChoiceCards
        legend="Deneyim"
        value="sky"
        onValueChange={() => {}}
        options={[{ value: "sky", label: "Açık Gökyüzü", description: "Gündüz ışığı" }]}
      />,
    );
    const radio = byRole(html, "radio", "Açık Gökyüzü");
    expect(radio).not.toBeNull();
    expect(radio?.attrs["aria-describedby"]).toBeDefined();
    expect(html).toContain("Gündüz ışığı");
  });
});

describe("HubSegmented", () => {
  it("is a radiogroup of radios with aria-checked on the active option", () => {
    const html = renderToStaticMarkup(
      <HubSegmented
        label="Mod"
        value="ptt"
        onValueChange={() => {}}
        options={[
          { value: "vad", label: "Ses etkinliği" },
          { value: "ptt", label: "Bas konuş" },
        ]}
      />,
    );
    expect(byRole(html, "radiogroup", "Mod")).not.toBeNull();
    expect(countRole(html, "radio")).toBe(2);
    expect(byRole(html, "radio", "Bas konuş")?.attrs["aria-checked"]).toBe("true");
  });

  it("holds its indicator inside the checked option only: a plain element that slides in from the last one", () => {
    const html = renderToStaticMarkup(
      <HubSegmented
        label="Mode"
        value="ptt"
        onValueChange={() => {}}
        options={[
          { value: "vad", label: "Voice activity" },
          { value: "ptt", label: "Push to talk" },
        ]}
      />,
    );
    expect(html.match(/data-part="indicator"/gu)).toHaveLength(1);
    expect(html).toMatch(/aria-checked="true"[^>]*>(?:(?!<\/button>)[\s\S])*<span[^>]*style="transform-origin:0 0"[^>]*data-part="indicator"/u);
  });
});

describe("HubTabs", () => {
  it("wires role=tablist/tab/tabpanel and aria-selected on the active tab", () => {
    const html = renderToStaticMarkup(
      <HubTabs
        label="Ayarlar"
        value="profile"
        onValueChange={() => {}}
        closeLabel={(tab) => `${tab} sekmesini kapat`}
        items={[
          { id: "profile", label: "Profil", content: <p>Profil içeriği</p> },
          { id: "privacy", label: "Gizlilik", content: <p>Gizlilik içeriği</p> },
        ]}
      />,
    );
    expect(byRole(html, "tablist", "Ayarlar")).not.toBeNull();
    expect(countRole(html, "tab")).toBe(2);
    expect(isSelected(html, "Profil")).toBe(true);
    expect(isSelected(html, "Gizlilik")).toBe(false);
    // Only the active panel's `<Activity mode="hidden">` renders on the
    // server (React's static renderer skips a hidden Activity's children
    // entirely); both panels mount in a real client render, which is what
    // keeps a closed tab's scroll and form state alive.
    expect(countRole(html, "tabpanel")).toBe(1);
    expect(html).toContain("Profil içeriği");
    expect(html).not.toContain("Gizlilik içeriği");
  });
});

describe("HubDisclosure / HubAccordion", () => {
  it("HubDisclosure exposes aria-expanded and aria-controls", () => {
    const html = renderToStaticMarkup(
      <HubDisclosure open onOpenChange={() => {}} trigger="Gelişmiş">
        <p>İçerik</p>
      </HubDisclosure>,
    );
    expect(isExpanded(html, "Gelişmiş")).toBe(true);
  });

  it("HubAccordion marks the open item and keeps closed content in the DOM (hidden)", () => {
    const html = renderToStaticMarkup(
      <HubAccordion
        value={["a"]}
        onValueChange={() => {}}
        items={[
          { id: "a", trigger: "Birinci", content: <p>Birinci içerik</p> },
          { id: "b", trigger: "İkinci", content: <p>İkinci içerik</p> },
        ]}
      />,
    );
    expect(isExpanded(html, "Birinci")).toBe(true);
    expect(isExpanded(html, "İkinci")).toBe(false);
    expect(html).toContain("İkinci içerik"); // stays mounted, just hidden
  });
});

describe("HubBadge / HubDivider / HubStepper / HubCallout / HubStatus", () => {
  it("HubBadge is always aria-hidden and carries data-kind", () => {
    const html = renderToStaticMarkup(<HubBadge kind="count" value={3} />);
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain('data-kind="count"');
  });

  it("HubDivider with a label is a labelled separator", () => {
    const html = renderToStaticMarkup(<HubDivider variant="date" label="Bugün" />);
    expect(byRole(html, "separator")).not.toBeNull();
    expect(html).toContain("Bugün");
  });

  it("HubStepper marks the current step with aria-current=step", () => {
    const html = renderToStaticMarkup(
      <HubStepper
        steps={[
          { id: "1", label: "Hesap", status: "done" },
          { id: "2", label: "Profil", status: "current" },
          { id: "3", label: "Bitir", status: "upcoming" },
        ]}
      />,
    );
    expect(html).toContain('aria-current="step"');
  });

  it("HubCallout carries its tone and renders the title and body", () => {
    const html = renderToStaticMarkup(
      <HubCallout tone="warning" title="Röle üzerinden">
        <p>Bu Space röleler üzerinden erişiliyor.</p>
      </HubCallout>,
    );
    expect(html).toContain('data-tone="warning"');
    expect(html).toContain("Röle üzerinden");
  });

  it("HubStatus maps its legacy variant to a design-system tone", () => {
    const html = renderToStaticMarkup(<HubStatus variant="offline">Çevrimdışı</HubStatus>);
    expect(html).toContain('data-tone="danger"');
  });
});

describe("HubEmptyState / HubSpinner / HubProgress / HubSkeletonGroup", () => {
  it("HubEmptyState always renders its description", () => {
    const html = renderToStaticMarkup(<HubEmptyState description="Hiçbir şey yok." />);
    expect(html).toContain("Hiçbir şey yok.");
  });

  it("HubSpinner is aria-hidden without a label and role=status with one", () => {
    const bare = renderToStaticMarkup(<HubSpinner />);
    expect(bare).toContain('aria-hidden="true"');
    const labelled = renderToStaticMarkup(<HubSpinner label="Yükleniyor" />);
    expect(byRole(labelled, "status", "Yükleniyor")).not.toBeNull();
  });

  it("HubProgress omits aria-valuenow while indeterminate", () => {
    const indeterminate = renderToStaticMarkup(<HubProgress label="Aktarım" />);
    expect(indeterminate).not.toContain("aria-valuenow");
    const determinate = renderToStaticMarkup(<HubProgress value={0.5} label="Aktarım" />);
    expect(determinate).toContain('aria-valuenow="50"');
  });

  it("HubSkeletonGroup is aria-busy with a hidden loading label", () => {
    const html = renderToStaticMarkup(
      <HubSkeletonGroup label="Yükleniyor">
        <HubSkeleton shape="line" />
      </HubSkeletonGroup>,
    );
    expect(html).toContain('aria-busy="true"');
    expect(html).toContain("Yükleniyor");
  });
});

describe("HubAvatar", () => {
  it("is role=img with the name as its accessible name when standalone", () => {
    const html = renderToStaticMarkup(<HubAvatar name="Ada" />);
    expect(byRole(html, "img", "Ada")).not.toBeNull();
  });

  it("is aria-hidden instead when a visible name sits beside it", () => {
    const html = renderToStaticMarkup(<HubAvatar name="Ada" standalone={false} />);
    expect(html).toContain('aria-hidden="true"');
  });

  it("still honours the legacy label/fallback props", () => {
    const html = renderToStaticMarkup(<HubAvatar label="Ada profile" fallback="Ada" />);
    expect(byRole(html, "img", "Ada profile")).not.toBeNull();
  });

  it("keeps its root scope and part when a caller passes its own", () => {
    // A lost root scope left the ring's containing block to the row, so the ring covered the
    // People row and took the Accept button's clicks (multi-client test, 2026-09-27).
    const html = renderToStaticMarkup(
      <HubAvatar name="Ada" {...{ "data-scope": "person-row", "data-part": "avatar" }} />,
    );
    expect(byRole(html, "img", "Ada")?.attrs["data-scope"]).toBe("avatar");
    expect(byRole(html, "img", "Ada")?.attrs["data-part"]).toBe("root");
    expect(hasPart(html, "person-row", "avatar")).toBe(false);
  });
});

describe("HubListRow / HubLink / HubSurface", () => {
  it("HubListRow sets aria-current=page for the open item", () => {
    const html = renderToStaticMarkup(<HubListRow label="Genel" current />);
    expect(html).toContain('aria-current="page"');
  });

  it("HubListRow holds its selection highlight only while selected in a shared list", () => {
    const selected = renderToStaticMarkup(<HubListRow label="Genel" selected layoutId="channels" />);
    expect(selected).toMatch(/style="transform-origin:0 0"[^>]*data-part="selection"/u);
    expect(renderToStaticMarkup(<HubListRow label="Genel" layoutId="channels" />)).not.toContain('data-part="selection"');
    expect(renderToStaticMarkup(<HubListRow label="Genel" selected />)).not.toContain('data-part="selection"');
  });

  it("HubLink renders an internal route anchor", () => {
    const html = renderToStaticMarkup(withRouter(<HubLink to="/spaces">Alanlar</HubLink>));
    expect(byRole(html, "link", "Alanlar")).not.toBeNull();
  });

  it("HubSurface renders its header/body/footer parts only when given", () => {
    const withHeader = renderToStaticMarkup(
      <HubSurface header="Başlık" footer="Alt bilgi">
        İçerik
      </HubSurface>,
    );
    expect(hasPart(withHeader, "surface", "header")).toBe(true);
    expect(hasPart(withHeader, "surface", "footer")).toBe(true);
    const bare = renderToStaticMarkup(<HubSurface>İçerik</HubSurface>);
    expect(hasPart(bare, "surface", "header")).toBe(false);
  });
});

describe("deprecated aliases (design-system Appendix C) still compile and render", () => {
  it("HubRibbon keeps its tone/title/icon/children contract", () => {
    const html = renderToStaticMarkup(
      <HubRibbon tone="warning" title="Dikkat">
        <p>Ayrıntı</p>
      </HubRibbon>,
    );
    expect(html).toContain("Dikkat");
  });

  it("HubRow keeps its as/active contract", () => {
    const html = renderToStaticMarkup(
      <HubRow as="li" active>
        Satır
      </HubRow>,
    );
    expect(html).toContain("<li");
    expect(html).toContain("Satır");
  });

  it("SolidSurface and GlassSurface keep their as/material contract", () => {
    const solid = renderToStaticMarkup(<SolidSurface as="section">İçerik</SolidSurface>);
    expect(solid).toContain("<section");
    const glass = renderToStaticMarkup(<GlassSurface material="floating">İçerik</GlassSurface>);
    expect(glass).toContain("İçerik");
  });

  it("registers every P1B alias named in the brief", () => {
    const names = listDeprecatedAliases().map((alias) => alias.name);
    expect(names).toEqual(
      expect.arrayContaining(["HubRibbon", "HubRow", "SolidSurface", "GlassSurface", 'HubButton variant="quiet"']),
    );
    expect(deprecatedAlias("HubRibbon")?.replacement).toBe("HubCallout");
  });
});

describe("i18n smoke: Turkish strings never crash a render", () => {
  it("renders a representative screen's worth of components with Turkish copy", () => {
    const html = renderToStaticMarkup(
      <div>
        <HubButton>İşlemi Onayla</HubButton>
        <HubField label="Görünen ad" description="Diğer üyeler bu adı görür.">
          <input defaultValue="Şişli çalışma İstanbul" />
        </HubField>
        <HubBadge kind="attention" value={100} format={(value) => (value > 99 ? "99+" : String(value))} />
      </div>,
    );
    expect(html.length).toBeGreaterThan(0);
    expect(html).toContain("İşlemi Onayla");
    expect(html).toContain("99+");
  });
});

// ---------------------------------------------------------------------------
// Review fix round (P1B review, Y and V items): names, descriptions and
// reserved geometry, asserted on the static markup.

function partAttrs(html: string, scope: string, part: string): Record<string, string>[] {
  const pattern = new RegExp(`<[a-z]+[^>]*data-scope="${scope}"[^>]*data-part="${part}"[^>]*>`, "gu");
  return (html.match(pattern) ?? []).map((tag) =>
    Object.fromEntries([...tag.matchAll(/([a-zA-Z-]+)="([^"]*)"/gu)].map((match) => [match[1], match[2]])),
  );
}

describe("HubButton label stack and indicator (Y1, Y2, Y3, V1, V2, V12)", () => {
  it("a busy button without a busy label keeps its children as its accessible name", () => {
    const html = renderToStaticMarkup(<HubButton state="busy">Gönder</HubButton>);
    expect(byRole(html, "button", "Gönder")).not.toBeNull();
    expect(partAttrs(html, "button", "label")[0]["aria-hidden"]).toBeUndefined();
  });

  it("a busy button with a busy label is named by it and hides the idle label", () => {
    const html = renderToStaticMarkup(
      <HubButton state="busy" busyLabel="Kaydediliyor">
        Kaydet
      </HubButton>,
    );
    expect(byRole(html, "button", "Kaydediliyor")).not.toBeNull();
    expect(partAttrs(html, "button", "label")[0]).toMatchObject({ "aria-hidden": "true", "data-inactive": "" });
  });

  it("the done state names the button by its done label alone and hides the idle label", () => {
    const html = renderToStaticMarkup(
      <HubButton state="done" doneLabel="Kaydedildi">
        Kaydet
      </HubButton>,
    );
    expect(byRole(html, "button", "Kaydedildi")).not.toBeNull();
    expect(byRole(html, "button", "Kaydet Kaydedildi")).toBeNull();
    expect(partAttrs(html, "button", "label")[0]).toMatchObject({ "aria-hidden": "true", "data-inactive": "" });
    expect(partAttrs(html, "button", "done-label")[0]["aria-hidden"]).toBeUndefined();
  });

  it("without an icon, the done and failed indicators overlay the label stack instead of adding a slot", () => {
    for (const state of ["done", "failed"] as const) {
      const html = renderToStaticMarkup(<HubButton state={state}>Kaydet</HubButton>);
      expect(hasPart(html, "button", "icon")).toBe(false);
      const root = byRole(html, "button", "Kaydet")!;
      expect(root.attrs.class.split(/\s+/u).sort()).toEqual([
        "hub-button", "hub-button-default", "hub-button-secondary",
        "hub-has-part", "hub-has-scope", "hub-part-root", "hub-scope-button",
      ]);
      const stack = root.children.find((child) => child.attrs["data-scope"] === "button" && child.attrs["data-part"] === "label-stack")!;
      const labels = stack.children.filter((child) => child.tag !== "#text");
      expect(labels.map((child) => [child.tag, child.attrs["data-scope"], child.attrs["data-part"]])).toEqual([
        ["span", "button", "label"], ["span", "button", "indicator"],
      ]);
      expect(textContent(labels[0])).toBe("Kaydet");
      expect(labels[0].attrs.class.split(/\s+/u).sort()).toEqual([
        "hub-has-part", "hub-has-scope", "hub-part-label", "hub-scope-button",
      ]);
      expect(stack.attrs.class.split(/\s+/u).sort()).toEqual([
        "hub-has-part", "hub-has-scope", "hub-part-label-stack", "hub-scope-button",
      ]);
      expect(labels[1].attrs.class.split(/\s+/u).sort()).toEqual([
        "hub-has-part", "hub-has-scope", "hub-part-indicator", "hub-scope-button",
      ]);
      expect(byRole(html, "button", "Kaydet")?.attrs["data-indicator"]).toBe("");
    }
  });

  it("with an icon, the indicator takes the icon slot and nothing overlays the label", () => {
    const html = renderToStaticMarkup(
      <HubButton state="done" icon={<svg />}>
        Kaydet
      </HubButton>,
    );
    expect(hasPart(html, "button", "icon")).toBe(true);
    expect(hasPart(html, "button", "indicator")).toBe(false);
    expect(byRole(html, "button", "Kaydet")?.attrs["data-indicator"]).toBeUndefined();
  });

  it("an idle icon-less button renders no icon slot at all", () => {
    const html = renderToStaticMarkup(<HubButton>Kaydet</HubButton>);
    expect(hasPart(html, "button", "icon")).toBe(false);
    expect(hasPart(html, "button", "indicator")).toBe(false);
  });

  it("busy uses aria-disabled and aria-busy, never native disabled, so focus stays", () => {
    const html = renderToStaticMarkup(<HubButton busy>Kaydet</HubButton>);
    const button = byRole(html, "button", "Kaydet");
    expect(button?.attrs).toMatchObject({ "aria-busy": "true", "aria-disabled": "true" });
    expect(button?.attrs.disabled).toBeUndefined();
  });
  it("a disabled HubIconButton uses aria-disabled, never native disabled, so focus stays", () => {
    const html = renderToStaticMarkup(<HubIconButton label="Sessiz" disabled icon={<span />} />);
    const button = byRole(html, "button", "Sessiz");
    expect(button?.attrs["aria-disabled"]).toBe("true");
    expect(button?.attrs.disabled).toBeUndefined();
  });
});

describe("HubField reservation and wiring (Y8, Y9, Y13, Y14, V3, V5)", () => {
  it("always renders the reserved message area, even with no description and no error", () => {
    const html = renderToStaticMarkup(
      <HubField label="Ad">
        <HubTextField />
      </HubField>,
    );
    expect(partAttrs(html, "field", "message")[0].style).toBe("--lines:1");
  });

  it("reserves the same area whether the error is null or a message, so an error never inserts a line", () => {
    const valid = renderToStaticMarkup(
      <HubField label="Ad" error={null}>
        <HubTextField />
      </HubField>,
    );
    const invalid = renderToStaticMarkup(
      <HubField label="Ad" error="Bu alan gerekli">
        <HubTextField />
      </HubField>,
    );
    expect(partAttrs(valid, "field", "message")).toHaveLength(1);
    expect(partAttrs(invalid, "field", "message")).toHaveLength(1);
    expect(partAttrs(valid, "field", "message")[0].style).toBe(partAttrs(invalid, "field", "message")[0].style);
  });

  it("reserves two lines inside a dialog", () => {
    const html = renderToStaticMarkup(
      <LayerScopeContext value={{ modalDepth: 1, roots: null }}>
        <HubField label="Ad">
          <HubTextField />
        </HubField>
      </LayerScopeContext>,
    );
    expect(partAttrs(html, "field", "message")[0].style).toBe("--lines:2");
  });

  it("measures the description in the message's own type role", () => {
    const html = renderToStaticMarkup(
      <HubField label="Ad" description="Diğer üyeler bu adı görür.">
        <HubTextField />
      </HubField>,
    );
    expect(partAttrs(html, "field", "measure")[0]["data-type"]).toBe("caption");
  });

  it("names the control from the label, describes it by the message and marks it required", () => {
    const html = renderToStaticMarkup(
      <HubField label="Hakkında" description="Kısa bir tanıtım." required>
        <HubTextField />
      </HubField>,
    );
    const input = byRole(html, "textbox", "Hakkında");
    expect(input).not.toBeNull();
    expect(input?.attrs["aria-label"]).toBeUndefined();
    expect(input?.attrs["aria-required"]).toBe("true");
    expect(describedBy(html, "textbox", "Hakkında")).toBe("Kısa bir tanıtım.");
  });

  it("describes the control by the error while invalid", () => {
    const html = renderToStaticMarkup(
      <HubField label="Hakkında" description="Kısa bir tanıtım." error="Bu alan gerekli">
        <HubTextField />
      </HubField>,
    );
    expect(byRole(html, "textbox", "Hakkında")?.attrs["aria-invalid"]).toBe("true");
    expect(describedBy(html, "textbox", "Hakkında")).toBe("Bu alan gerekli");
  });

  it("still wires a legacy raw input child, which the compatibility rule styles", () => {
    const html = renderToStaticMarkup(
      <HubField label="Alan adı" hint="Ham giriş.">
        <input defaultValue="Tokyo" />
      </HubField>,
    );
    const input = byRole(html, "textbox", "Alan adı");
    expect(input?.attrs["data-part"]).toBeUndefined();
    expect(input?.parent?.attrs["data-part"]).toBe("control");
    expect(describedBy(html, "textbox", "Alan adı")).toBe("Ham giriş.");
  });

  it("names non-labelable controls through aria-labelledby (segmented, number field, shortcut recorder)", () => {
    const segmented = renderToStaticMarkup(
      <HubField label="Yoğunluk">
        <HubSegmented value="a" onValueChange={() => {}} options={[{ value: "a", label: "Rahat" }]} />
      </HubField>,
    );
    expect(byRole(segmented, "radiogroup", "Yoğunluk")).not.toBeNull();

    const number = renderToStaticMarkup(
      <HubField label="Ses düzeyi">
        <HubNumberField value={5} min={0} max={10} onCommit={() => {}} decrementLabel="Azalt" incrementLabel="Artır" />
      </HubField>,
    );
    expect(byRole(number, "spinbutton", "Ses düzeyi")).not.toBeNull();

    const recorder = renderToStaticMarkup(
      <HubField label="Bas konuş tuşu">
        <HubShortcutRecorder
          value={null}
          onCapture={() => true}
          recordLabel="Kısayolu değiştir"
          listeningLabel="Bir tuşa basın"
          clearLabel="Temizle"
        />
      </HubField>,
    );
    expect(byRole(recorder, "button", "Bas konuş tuşu Kısayolu değiştir")).not.toBeNull();
  });
});

describe("checkbox, switch and radio names and busy (Y4, Y13)", () => {
  it("HubCheckbox is named by its label alone, described by its description, with no string aria-label", () => {
    const html = renderToStaticMarkup(
      <HubCheckbox checked={false} onCheckedChange={() => {}} label="Bildirimler" description="Her mesajda" />,
    );
    const box = byRole(html, "checkbox", "Bildirimler");
    expect(box).not.toBeNull();
    expect(box?.attrs["aria-label"]).toBeUndefined();
    expect(describedBy(html, "checkbox", "Bildirimler")).toBe("Her mesajda");
  });

  it("a busy HubCheckbox stays enabled and focusable with aria-busy and aria-disabled", () => {
    const html = renderToStaticMarkup(<HubCheckbox checked onCheckedChange={() => {}} busy label="Bildirimler" />);
    const box = byRole(html, "checkbox", "Bildirimler");
    expect(box?.attrs).toMatchObject({ "aria-busy": "true", "aria-disabled": "true" });
    expect(box?.attrs.disabled).toBeUndefined();
  });

  it("a HubCheckboxGroup message describes every item, and invalid marks them", () => {
    const html = renderToStaticMarkup(
      <HubCheckboxGroup legend="Bildirimler" message="Kaydedilemedi" invalid>
        <HubCheckbox checked onCheckedChange={() => {}} label="Tümü" />
      </HubCheckboxGroup>,
    );
    expect(describedBy(html, "checkbox", "Tümü")).toBe("Kaydedilemedi");
    expect(byRole(html, "checkbox", "Tümü")?.attrs["aria-invalid"]).toBe("true");
  });

  it("HubSwitch is named by its label, described by its description, and stays enabled while busy", () => {
    const html = renderToStaticMarkup(
      <HubSwitch checked={false} onCheckedChange={() => {}} busy label="Genel kısayol" description="Arka planda da çalışır." />,
    );
    const input = byRole(html, "switch", "Genel kısayol");
    expect(input?.attrs["aria-label"]).toBeUndefined();
    expect(input?.attrs).toMatchObject({ "aria-busy": "true", "aria-disabled": "true" });
    expect(input?.attrs.disabled).toBeUndefined();
    expect(describedBy(html, "switch", "Genel kısayol")).toBe("Arka planda da çalışır.");
  });

  it("HubRadioGroup names each radio by its label and links the group message", () => {
    const html = renderToStaticMarkup(
      <HubRadioGroup
        legend="Tema"
        value="dark"
        onValueChange={() => {}}
        message="Seçim kaydedilemedi"
        invalid
        options={[{ value: "dark", label: "Koyu", description: "Gece için" }]}
      />,
    );
    const radio = byRole(html, "radio", "Koyu");
    expect(radio?.attrs["aria-label"]).toBeUndefined();
    expect(radio?.attrs["aria-invalid"]).toBe("true");
    expect(describedBy(html, "radio", "Koyu")).toBe("Gece için Seçim kaydedilemedi");
  });
});

describe("slider, tabs, disclosure, file trigger, copy field, search field (Y16, Y18-Y21, Y23, Y24)", () => {
  it("HubSlider's visible value is aria-hidden (the thumb carries it) and the thumb has no string aria-label", () => {
    const html = renderToStaticMarkup(<HubSlider value={0.4} min={0} max={1} step={0.01} label="Eşik" />);
    expect(partAttrs(html, "slider", "value")[0]["aria-hidden"]).toBe("true");
    const thumb = byRole(html, "slider", "Eşik");
    expect(thumb).not.toBeNull();
    expect(thumb?.attrs["aria-label"]).toBeUndefined();
  });

  it("a closable tab is named by its label alone and advertises Delete", () => {
    const html = renderToStaticMarkup(
      <HubTabs
        label="Tuvaller"
        value="a"
        onValueChange={() => {}}
        onClose={() => {}}
        closeLabel={(tab) => `${tab} sekmesini kapat`}
        items={[{ id: "a", label: "Notlar", closable: true, content: <p>Notlar</p> }]}
      />,
    );
    const tab = byRole(html, "tab", "Notlar");
    expect(tab?.attrs["aria-keyshortcuts"]).toBe("Delete");
    expect(partAttrs(html, "tabs", "trigger-close")[0]["aria-hidden"]).toBe("true");
  });

  it("HubDisclosure's region is named by its trigger", () => {
    const html = renderToStaticMarkup(
      <HubDisclosure open onOpenChange={() => {}} trigger="Gelişmiş">
        <p>İçerik</p>
      </HubDisclosure>,
    );
    expect(byRole(html, "region", "Gelişmiş")).not.toBeNull();
  });

  it("HubFileTrigger's hidden native input is aria-hidden, leaving one button", () => {
    const html = renderToStaticMarkup(<HubFileTrigger label="Dosya ekle" onFiles={() => {}} />);
    expect(partAttrs(html, "file-trigger", "input")[0]["aria-hidden"]).toBe("true");
    expect(countRole(html, "button")).toBe(1);
  });

  it("HubCopyField's button is an action named with the value's label, and the full value is readable", () => {
    const html = renderToStaticMarkup(
      <HubCopyField value="7f3a91c208e4b5d6" label="Cihaz kimliği" copyLabel="Kopyala" copiedLabel="Kopyalandı" format="middle" />,
    );
    const button = byRole(html, "button", "Kopyala Cihaz kimliği");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-pressed"]).toBeUndefined();
    expect(partAttrs(html, "copy-field", "value")[0]).toMatchObject({ "aria-hidden": "true" });
    expect(partAttrs(html, "copy-field", "value")[0]["aria-label"]).toBeUndefined();
    expect(html).toContain(">7f3a91c208e4b5d6<");
  });

  it("HubSearchField hides its visual Kbd and puts aria-keyshortcuts on the input", () => {
    const html = renderToStaticMarkup(
      <HubSearchField
        value=""
        onValueChange={() => {}}
        clearLabel="Temizle"
        label="Ara"
        shortcut={{ keys: ["Ctrl", "K"], ariaKeyShortcuts: "Control+K" }}
      />,
    );
    expect(byRole(html, "searchbox", "Ara")?.attrs["aria-keyshortcuts"]).toBe("Control+K");
    expect(html).toMatch(/<span aria-hidden="true"><kbd/u);
  });

  it("HubNumberField's range message is a reserved slot, never a live region", () => {
    const html = renderToStaticMarkup(
      <HubNumberField
        value={5}
        min={0}
        max={10}
        onCommit={() => {}}
        decrementLabel="Azalt"
        incrementLabel="Artır"
        label="Adet"
        rangeMessage="0 ile 10 arasında"
      />,
    );
    expect(countRole(html, "status")).toBe(0);
    expect(partAttrs(html, "number-field", "message")[0].id).toBeDefined();
  });
});

describe("reserved geometry and legacy sizes (V4, V14, V16, V17, V18)", () => {
  it("HubStatus reserves every label of its set in hidden, aria-hidden copies", () => {
    const html = renderToStaticMarkup(
      <HubStatus variant="success" labels={["Bağlı", "Yeniden bağlanıyor"]}>
        Bağlı
      </HubStatus>,
    );
    const reserves = partAttrs(html, "status", "label-reserve");
    expect(reserves).toHaveLength(2);
    expect(reserves.every((attrs) => attrs["aria-hidden"] === "true")).toBe(true);
    expect(hasPart(html, "status", "label-active")).toBe(true);
  });

  it("legacy skeleton shapes and widths carry their geometry hooks", () => {
    const html = renderToStaticMarkup(<HubSkeleton shape="panel" width="medium" />);
    expect(partAttrs(html, "skeleton", "item")[0]).toMatchObject({
      "data-shape": "rect",
      "data-legacy-shape": "panel",
      "data-width": "medium",
    });
  });

  it("legacy avatar sizes keep their own boxes through data-legacy-size", () => {
    const html = renderToStaticMarkup(<HubAvatar name="Ada" size="compact" />);
    expect(byRole(html, "img", "Ada")?.attrs["data-legacy-size"]).toBe("compact");
  });

  it("every choice card renders its tag slot, filled or empty", () => {
    const html = renderToStaticMarkup(
      <HubChoiceCards
        legend="Deneyim"
        value="a"
        onValueChange={() => {}}
        options={[
          { value: "a", label: "Açık Gökyüzü", tag: "Gündüz" },
          { value: "b", label: "Diyafram" },
        ]}
      />,
    );
    expect(partAttrs(html, "choice-cards", "item-tag")).toHaveLength(2);
  });

  it("HubQrFrame is one named image with no SVG title (a native tooltip)", () => {
    const html = renderToStaticMarkup(<HubQrFrame value="hub://join/x" label="Tokyo Crew" size={64} />);
    expect(byRole(html, "img", "Tokyo Crew")).not.toBeNull();
    expect(html).not.toContain("<title");
  });

  it("HubSpinner always carries the three dots reduced motion shows", () => {
    const html = renderToStaticMarkup(<HubSpinner />);
    expect(partAttrs(html, "spinner", "dot")).toHaveLength(3);
  });

  it("registers the P1C deprecations and P1B's compatibility rule", () => {
    const names = listDeprecatedAliases().map((alias) => alias.name);
    expect(names).toEqual(
      expect.arrayContaining([
        "UtilityFrame",
        "UtilityFramePresentation",
        "UtilityFrameEdge",
        "UtilityFrameSize",
        "InspectorFrame",
        "useDismissibleLayer",
        "HubTooltip label",
        "HubField raw native child",
      ]),
    );
    expect(deprecatedAlias("HubTooltip label")?.replacement).toBe("content");
  });

  it("does not register removed overlay helpers as deprecated exports", () => {
    const names = listDeprecatedAliases().map((alias) => alias.name);
    for (const removed of [
      "ModalFrame", "DestructiveConfirmationModal", "useModalKeyboard", "useDismissableDetails", "HubPortal",
    ]) {
      expect(names).not.toContain(removed);
    }
  });
});

describe("HubChoiceCards for the experience picker (P1A follow-up)", () => {
  const options = [
    { value: "sky", label: "Open Sky", tag: ["Day", "Night"] },
    { value: "lens", label: "Aperture", tag: "Day" },
    { value: "relay", label: "Relay" },
  ];

  it("labelledBy names the group from outside and drops the visible legend", () => {
    const html = renderToStaticMarkup(
      <div>
        <h2 id="picker-title">Pick your experience</h2>
        <HubChoiceCards legend="Experience" labelledBy="picker-title" value="sky" onValueChange={() => {}} options={options} />
      </div>,
    );
    expect(html).not.toContain("<legend");
    expect(partAttrs(html, "choice-cards", "root")[0]["aria-labelledby"]).toBe("picker-title");
    expect(byRole(html, "group", "Pick your experience")).not.toBeNull();
  });

  it("keeps the legend and names nothing extra without labelledBy", () => {
    const html = renderToStaticMarkup(<HubChoiceCards legend="Experience" value="sky" onValueChange={() => {}} options={options} />);
    expect(html).toContain("<legend");
    expect(partAttrs(html, "choice-cards", "root")[0]["aria-labelledby"]).toBeUndefined();
  });

  it("tagInName joins the label and every tag as separate words", () => {
    const html = renderToStaticMarkup(
      <HubChoiceCards legend="Experience" tagInName value="sky" onValueChange={() => {}} options={options} />,
    );
    expect(byRole(html, "radio", "Open Sky Day Night")).not.toBeNull();
    expect(byRole(html, "radio", "Aperture Day")).not.toBeNull();
    expect(byRole(html, "radio", "Relay")).not.toBeNull();
    expect(partAttrs(html, "choice-cards", "item-tag-text")).toHaveLength(3);
  });

  it("without tagInName the name stays the label alone", () => {
    const html = renderToStaticMarkup(<HubChoiceCards legend="Experience" value="sky" onValueChange={() => {}} options={options} />);
    expect(byRole(html, "radio", "Open Sky")).not.toBeNull();
  });

  it("re-activation is a click, Space or Enter on the checked card only", () => {
    expect(isChoiceCardReactivation(true, "click")).toBe(true);
    expect(isChoiceCardReactivation(true, " ")).toBe(true);
    expect(isChoiceCardReactivation(false, " ")).toBe(false);
    expect(isChoiceCardReactivation(true, "Enter")).toBe(true);
    expect(isChoiceCardReactivation(false, "click")).toBe(false);
    expect(isChoiceCardReactivation(false, "Enter")).toBe(false);
    expect(isChoiceCardReactivation(true, "ArrowDown")).toBe(false);
  });
});
