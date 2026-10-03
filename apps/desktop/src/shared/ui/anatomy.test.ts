import { createElement, createRef, type Ref } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { anatomyClass, anatomyProps, encodeAnatomyAtom, setAnatomy, syncAnatomy } from "./anatomy";

function element(initial: Record<string, string> = {}) {
  const attributes = new Map(Object.entries(initial));
  return {
    getAttribute: (name: string) => attributes.get(name) ?? null,
    setAttribute: (name: string, value: string) => { attributes.set(name, value); },
    removeAttribute: (name: string) => { attributes.delete(name); },
  } as unknown as Element;
}

describe("anatomy class hooks", () => {
  it("preserves literal atoms and encodes whitespace, quotes, Unicode and underscores injectively", () => {
    expect(encodeAnatomyAtom("button-root")).toBe("button-root");
    expect(encodeAnatomyAtom("a_b")).toBe("a_5f_b");
    expect(encodeAnatomyAtom(" ")).toBe("_20_");
    expect(encodeAnatomyAtom("_20_")).toBe("_5f_20_5f_");
    expect(encodeAnatomyAtom('"')).toBe("_22_");
    expect(encodeAnatomyAtom("ç😀")).toBe("_e7__1f600_");
    expect(encodeAnatomyAtom("")).toBe("_");
    expect(encodeAnatomyAtom("_")).toBe("_5f_");
  });

  it("matches attribute presence, including empty strings, zero and false", () => {
    expect(anatomyClass(null, undefined)).toBe("");
    expect(anatomyClass("", 0)).toBe("hub-has-scope hub-scope-_ hub-has-part hub-part-0");
    expect(anatomyClass(false, "root")).toBe("hub-has-scope hub-scope-false hub-has-part hub-part-root");
  });

  it("retags forwarded classes without dropping legacy or unrelated class tokens", () => {
    expect(anatomyClass("row", "action", "old hub-has-scope hub-scope-button hub-has-part hub-part-root theme"))
      .toBe("old theme hub-has-scope hub-scope-row hub-has-part hub-part-action");
    expect(anatomyClass(undefined, undefined, "old hub-part-root hub-has-part")).toBe("old");
  });

  it("snapshots completed props once and preserves their override order and callback identity", () => {
    const reads: string[] = [];
    const onClick = () => undefined;
    const source = {
      get "data-scope"() { reads.push("scope"); return "new"; },
      get "data-part"() { reads.push("part"); return "root"; },
      get className() { reads.push("class"); return "legacy hub-scope-old"; },
      onClick,
      "data-state": "ready",
    };
    const defaults = { "data-scope": "default" };
    const completed = anatomyProps("button", { ...defaults, ...source });
    expect(reads).toEqual(["scope", "part", "class"]);
    expect(completed["data-scope"]).toBe("new");
    expect(completed["data-state"]).toBe("ready");
    expect(completed.onClick).toBe(onClick);
    expect(completed.className).toBe("legacy hub-has-scope hub-scope-new hub-has-part hub-part-root");
  });

  it("provides intrinsic contextual event types and retains data attributes in rendered markup", () => {
    const ref = createRef<HTMLInputElement>();
    const props = anatomyProps("input", {
      ref,
      "data-scope": "field",
      "data-part": "input",
      "data-state": "ready",
      onChange: (event) => {
        void event.currentTarget.value;
        // @ts-expect-error An input's event target is not an anchor; this must not become any.
        void event.currentTarget.href;
      },
    });
    const inputRef: Ref<HTMLInputElement> = props.ref;
    expect(inputRef).toBe(ref);
    // @ts-expect-error The explicit input tag must reject an SVG ref.
    anatomyProps("input", { ref: createRef<SVGSVGElement>() });
    const html = renderToStaticMarkup(createElement("input", props));
    expect(html).toContain('data-scope="field"');
    expect(html).toContain('data-part="input"');
    expect(html).toContain('data-state="ready"');
    expect(html).toContain('class="hub-has-scope hub-scope-field hub-has-part hub-part-input"');
  });

  it("preserves required extra props without inventing an intrinsic ref in the returned bag", () => {
    const props = anatomyProps("a", {
      "data-scope": "link",
      to: "/home",
      onClick: (event) => { void event.currentTarget.href; },
    });
    const destination: string = props.to;
    expect(destination).toBe("/home");
    // @ts-expect-error A ref was not supplied; normalization does not fabricate one in its type.
    void props.ref;
    expect("ref" in props).toBe(false);
  });

  it("syncs cloned or overwritten imperative tags using their final attributes", () => {
    const node = element({ "data-scope": "world", "data-part": "copy", class: "legacy hub-scope-shell hub-part-root" });
    syncAnatomy(node);
    expect(node.getAttribute("class")).toBe("legacy hub-has-scope hub-scope-world hub-has-part hub-part-copy");
    expect(node.getAttribute("data-part")).toBe("copy");
    node.setAttribute("class", "replacement");
    syncAnatomy(node);
    expect(node.getAttribute("class")).toBe("replacement hub-has-scope hub-scope-world hub-has-part hub-part-copy");
  });

  it("handles part-only elements, retags, and removal without stale scope tokens", () => {
    const node = element({ class: "legacy" });
    setAnatomy(node, undefined, "ghost");
    expect(node.getAttribute("data-scope")).toBeNull();
    expect(node.getAttribute("class")).toBe("legacy hub-has-part hub-part-ghost");
    setAnatomy(node, "scene", "root");
    expect(node.getAttribute("class")).toBe("legacy hub-has-scope hub-scope-scene hub-has-part hub-part-root");
    setAnatomy(node, null, null);
    expect(node.getAttribute("class")).toBe("legacy");
    expect(node.getAttribute("data-part")).toBeNull();
  });
});
