import { describe, expect, it } from "vitest";

import {
  accessibleDescriptionOf,
  accessibleNameOf,
  byRole,
  countRole,
  describedBy,
  hasPart,
  isChecked,
  isExpanded,
  isPressed,
  isSelected,
  optionValues,
  parseMarkup,
  roleOf,
  textContent,
} from "./markup";

describe("byRole", () => {
  it("finds the first element with a role", () => {
    const html = '<div data-scope="button" data-part="root" role="button">Save</div>';
    const node = byRole(html, "button");
    expect(node).not.toBeNull();
    expect(node!.attrs["data-scope"]).toBe("button");
  });

  it("filters by accessible name when given one", () => {
    const html = [
      '<button role="button">Save</button>',
      '<button role="button">Cancel</button>',
    ].join("");
    expect(byRole(html, "button", "Cancel")?.attrs).toBeDefined();
    expect(textContent(byRole(html, "button", "Cancel")!)).toBe("Cancel");
  });

  it("resolves an accessible name from aria-label over text content", () => {
    const html = '<button aria-label="Close dialog">X</button>';
    expect(byRole(html, "button", "Close dialog")).not.toBeNull();
  });

  it("resolves an accessible name from aria-labelledby, joining every referenced id", () => {
    const html = [
      '<span id="a">Delete</span> <span id="b">channel</span>',
      '<div role="button" aria-labelledby="a b"></div>',
    ].join("");
    expect(byRole(html, "button", "Delete channel")).not.toBeNull();
  });

  it("resolves an implicit role from the tag (button, heading, list, textbox)", () => {
    const html = [
      "<button>Go</button>",
      "<h2>Title</h2>",
      "<ul><li>one</li></ul>",
      '<input type="text" aria-label="Name" />',
      '<a href="/spaces">Spaces</a>',
      "<span>not a link</span>",
    ].join("");
    expect(byRole(html, "button", "Go")).not.toBeNull();
    expect(byRole(html, "heading", "Title")).not.toBeNull();
    expect(byRole(html, "list")).not.toBeNull();
    expect(byRole(html, "listitem", "one")).not.toBeNull();
    expect(byRole(html, "textbox", "Name")).not.toBeNull();
    expect(byRole(html, "link", "Spaces")).not.toBeNull();
  });

  it("distinguishes checkbox, radio and searchbox inputs by type", () => {
    const html = [
      '<input type="checkbox" aria-label="Enabled" />',
      '<input type="radio" aria-label="Sky" />',
      '<input type="search" aria-label="Search" />',
    ].join("");
    expect(byRole(html, "checkbox", "Enabled")).not.toBeNull();
    expect(byRole(html, "radio", "Sky")).not.toBeNull();
    expect(byRole(html, "searchbox", "Search")).not.toBeNull();
  });

  it("returns null when nothing matches", () => {
    expect(byRole("<div>hi</div>", "button")).toBeNull();
    expect(byRole('<button role="button">Save</button>', "button", "Cancel")).toBeNull();
  });

  it("never confuses a self-closing void element with its following siblings", () => {
    const html = '<div><input type="text" aria-label="Name" /><span role="status">ready</span></div>';
    expect(byRole(html, "textbox", "Name")).not.toBeNull();
    expect(byRole(html, "status")).not.toBeNull();
  });

  it("does not let a '>' or a nested quote inside an attribute end the tag early", () => {
    const html = '<div data-label="a &gt; b" role="button">Next</div>';
    const node = byRole(html, "button", "Next");
    expect(node).not.toBeNull();
    expect(node!.attrs["data-label"]).toBe("a > b");
  });
});

describe("countRole", () => {
  it("counts every element with the role", () => {
    const html = '<ul role="listbox"><li role="option">a</li><li role="option">b</li></ul>';
    expect(countRole(html, "option")).toBe(2);
    expect(countRole(html, "listbox")).toBe(1);
    expect(countRole(html, "tab")).toBe(0);
  });
});

describe("isChecked / isPressed / isSelected / isExpanded", () => {
  it("reads aria-checked by accessible name (checkbox, radio, switch alike)", () => {
    const html = [
      '<input type="checkbox" aria-checked="true" aria-label="Notifications" />',
      '<input type="checkbox" aria-checked="false" aria-label="Sound" />',
    ].join("");
    expect(isChecked(html, "Notifications")).toBe(true);
    expect(isChecked(html, "Sound")).toBe(false);
    expect(isChecked(html, "Unknown")).toBe(false);
  });

  it("reads aria-pressed for a toggle button", () => {
    const html = '<button aria-pressed="true" aria-label="Mute">Mute</button>';
    expect(isPressed(html, "Mute")).toBe(true);
  });

  it("reads aria-selected for a tab, option or row", () => {
    const html = '<div role="tab" aria-selected="true">General</div>';
    expect(isSelected(html, "General")).toBe(true);
  });

  it("reads aria-expanded for a disclosure or combobox trigger", () => {
    const html = '<button aria-expanded="false" aria-label="Filters">Filters</button>';
    expect(isExpanded(html, "Filters")).toBe(false);
  });
});

describe("optionValues", () => {
  it("collects data-value from every option inside the named listbox", () => {
    const html = [
      '<div role="listbox" aria-label="Look">',
      '  <div role="option" data-value="sky-light">Open Sky</div>',
      '  <div role="option" data-value="night-dark">Night Transit</div>',
      "</div>",
    ].join("");
    expect(optionValues(html, "Look")).toEqual(["sky-light", "night-dark"]);
  });

  it("is empty for an unknown listbox", () => {
    expect(optionValues("<div>nothing here</div>", "Look")).toEqual([]);
  });

  it("skips an option with no data-value rather than pushing undefined", () => {
    const html = '<div role="listbox" aria-label="Look"><div role="option">no value</div></div>';
    expect(optionValues(html, "Look")).toEqual([]);
  });
});

describe("hasPart", () => {
  it("finds an element by its anatomy hooks", () => {
    const html = '<span data-scope="switch" data-part="track"><span data-scope="switch" data-part="thumb"></span></span>';
    expect(hasPart(html, "switch", "track")).toBe(true);
    expect(hasPart(html, "switch", "thumb")).toBe(true);
    expect(hasPart(html, "switch", "label")).toBe(false);
    expect(hasPart(html, "slider", "thumb")).toBe(false);
  });
});

describe("parseMarkup / roleOf / textContent / accessibleNameOf", () => {
  it("builds a queryable tree from a realistic component fragment", () => {
    const html = [
      '<button data-scope="button" data-part="root" data-variant="primary" data-state="idle">',
      '  <span data-scope="button" data-part="label-stack">Send</span>',
      "</button>",
    ].join("");
    const root = parseMarkup(html);
    const button = root.children[0];
    expect(button.tag).toBe("button");
    expect(button.attrs["data-state"]).toBe("idle");
    expect(roleOf(button)).toBe("button");
    expect(textContent(button).trim()).toBe("Send");
    expect(accessibleNameOf(button, root)).toBe("Send");
  });

  it("decodes HTML entities in text and attributes", () => {
    const root = parseMarkup('<div title="Tom &amp; Jerry">A &lt; B &amp;&amp; B &gt; C</div>');
    expect(root.children[0].attrs.title).toBe("Tom & Jerry");
    expect(textContent(root.children[0])).toBe("A < B && B > C");
  });

  it("tolerates a stray or mismatched closing tag without throwing", () => {
    expect(() => parseMarkup("<div><span>oops</div></span>")).not.toThrow();
  });
});

describe("names and descriptions follow accname order and skip hidden content", () => {
  it("prefers aria-labelledby over aria-label", () => {
    const html = '<span id="l">Kopyala</span><button aria-label="Copy" aria-labelledby="l">x</button>';
    expect(byRole(html, "button", "Kopyala")).not.toBeNull();
    expect(byRole(html, "button", "Copy")).toBeNull();
  });

  it("skips aria-hidden and hidden descendants in a name from content", () => {
    const html = '<button><span aria-hidden="true">Kaydet</span><span>Kaydedildi</span><span hidden>x</span></button>';
    expect(byRole(html, "button", "Kaydedildi")).not.toBeNull();
  });

  it("still reads a hidden element that aria-labelledby references directly", () => {
    const html = '<span id="h" hidden>Cihaz kimliği</span><button aria-labelledby="h">x</button>';
    expect(byRole(html, "button", "Cihaz kimliği")).not.toBeNull();
  });

  it("describedBy joins every referenced description", () => {
    const html = '<input aria-label="Ad" aria-describedby="a b" /><span id="a">Bir</span><span id="b">İki</span>';
    expect(describedBy(html, "textbox", "Ad")).toBe("Bir İki");
    expect(describedBy(html, "textbox", "Yok")).toBeUndefined();
  });
});

describe("implicit roles (HTML-AAM)", () => {
  it.each([
    ["<article>a</article>", "article", 1],
    ["<main>a</main>", "main", 1],
    ["<nav>a</nav>", "navigation", 1],
    ["<aside>a</aside>", "complementary", 1],
    ["<header>a</header>", "banner", 1],
    ["<footer>a</footer>", "contentinfo", 1],
    ["<article><header>a</header><footer>b</footer></article>", "banner", 0],
    ["<section><footer>b</footer></section>", "contentinfo", 0],
    ["<main><header>a</header></main>", "banner", 0],
    ['<section aria-label="Members">a</section>', "region", 1],
    ['<span id="t">Members</span><section aria-labelledby="t">a</section>', "region", 1],
    ["<section>a</section>", "region", 0],
    ["<ul><li>a</li><li>b</li></ul>", "list", 1],
    ["<ol><li>a</li></ol>", "listitem", 1],
    ['<img alt="Ada" src="a.png" />', "img", 1],
    ['<img alt="" src="a.png" />', "img", 0],
    ['<img alt="" src="a.png" />', "presentation", 1],
  ] as const)("%s has %i x %s", (html, role, count) => {
    expect(countRole(html, role)).toBe(count);
  });

  it("names an img by its alt and an article by its label", () => {
    expect(byRole('<img alt="Ada Lovelace" src="a.png" />', "img", "Ada Lovelace")).not.toBeNull();
    expect(byRole('<article aria-label="Ada, 10:42">Hello</article>', "article", "Ada, 10:42")).not.toBeNull();
  });
});

describe("text alternatives of descendants (accname 2C, 2D, 2F)", () => {
  it.each([
    [
      "a nested svg img's aria-label",
      '<p aria-label="Row" aria-describedby="d">x</p><span id="d">Sent <svg role="img" aria-label="Delivered"></svg></span>',
      "Sent Delivered",
    ],
    [
      "a nested img's alt",
      '<p aria-label="Row" aria-describedby="d">x</p><span id="d"><img alt="Relayed" src="r.png" /> 10:42</span>',
      "Relayed 10:42",
    ],
    [
      "the referenced node's own aria-label before its content",
      '<p aria-label="Row" aria-describedby="d">x</p><span id="d" aria-label="Edited">ignored</span>',
      "Edited",
    ],
    [
      "nothing from an aria-hidden descendant, even with a label",
      '<p aria-label="Row" aria-describedby="d">x</p><span id="d">10:42<svg aria-hidden="true" role="img" aria-label="Tick"></svg></span>',
      "10:42",
    ],
    [
      "each referenced node in order",
      '<p aria-label="Row" aria-describedby="a b">x</p><span id="a">Ada</span><span id="b"><i role="img" aria-label="Pinned"></i></span>',
      "Ada Pinned",
    ],
  ] as const)("a description includes %s", (_case, html, expected) => {
    expect(describedByOf(html)).toBe(expected);
  });

  it("a name from content uses each descendant's own text alternative", () => {
    const html = '<button>Send <svg role="img" aria-label="with a relay"></svg></button>';
    expect(byRole(html, "button", "Send with a relay")).not.toBeNull();
  });
});

/** The description of the first element carrying aria-describedby (the rows above have no implicit role). */
function describedByOf(html: string): string | undefined {
  const root = parseMarkup(html);
  const stack = [root];
  while (stack.length > 0) {
    const node = stack.shift()!;
    if (node.attrs["aria-describedby"] !== undefined) return accessibleDescriptionOf(node, root);
    stack.push(...node.children);
  }
  return undefined;
}
