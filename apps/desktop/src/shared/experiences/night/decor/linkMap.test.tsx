// Night Transit's link map: which line each person rides, who is left for
// "+N", the station signs, and the list read aloud. Rendered with
// renderToStaticMarkup in en and tr.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import type { LinkEdge, LinkNode } from "../../../theme/decorSlots";
import { LinkMap, planLanes, stationSign, type Lane } from "./LinkMap";

const me: LinkNode = { id: "me", kind: "self", label: "You" };
const peer = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "peer", label: id, ...extra });
const device = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "device", label: id, ...extra });
const edge = (to: string, path: LinkEdge["path"], live = false): LinkEdge => ({ from: "me", to, path, live });

/** The people a lane holds, by station. */
const held = (lane: Lane) => lane.stations.map((station) => (station.kind === "person" ? station.node.id : `+${station.count}`));

function render(element: ReactElement, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {element}
    </I18nProvider>,
  );
}

function findAll(root: MarkupNode, attrs: Record<string, string>): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (Object.entries(attrs).every(([name, value]) => node.attrs[name] === value)) found.push(node);
    node.children.forEach(visit);
  };
  visit(root);
  return found;
}

describe("Night's lines (planLanes)", () => {
  it("puts direct people two to a line and a relayed one alone on the bottom line, the rest for +N", () => {
    const nodes = [me, peer("a"), peer("b"), peer("c"), peer("d"), peer("e")];
    const edges = [edge("a", "direct"), edge("b", "direct"), edge("c", "direct"), edge("d", "relayed")];
    const lanes = planLanes(nodes, edges, "me");
    expect(lanes.map((lane) => [lane.path, lane.index, held(lane)])).toEqual([
      ["direct", 0, ["a", "b"]],
      ["direct", 1, ["c", "+1"]],
      ["relayed", 2, ["d"]],
    ]);
  });

  it("draws a person who is here without a link on a line of its own path, after the linked", () => {
    const lanes = planLanes([me, peer("a"), peer("b"), peer("c")], [edge("a", "direct")], "me");
    expect(lanes.map((lane) => [lane.path, held(lane)])).toEqual([
      ["direct", ["a"]],
      ["none", ["b", "c"]],
    ]);
  });

  it("draws a device on a neutral line, whatever people ride", () => {
    const lanes = planLanes([me, device("mac"), peer("a")], [edge("mac", null), edge("a", "direct")], "me");
    expect(lanes.map((lane) => [lane.path, held(lane)])).toEqual([
      ["direct", ["a"]],
      ["unknown", ["mac"]],
    ]);
  });

  it("keeps a relayed person a line, however many people are direct", () => {
    const direct = Array.from({ length: 9 }, (_unused, index) => peer(`d${index}`));
    const nodes = [me, ...direct, peer("r")];
    const edges = [...direct.map((node) => edge(node.id, "direct")), edge("r", "relayed")];
    const lanes = planLanes(nodes, edges, "me");
    const relayed = lanes.filter((lane) => lane.path === "relayed");
    expect(relayed.map(held)).toEqual([["r"]]);
    expect(lanes).toHaveLength(3);
    // Nine direct people, two lines of two: the +N takes the last station of the last unrelayed line
    // and the five beyond it, six in all.
    expect(lanes.map(held)).toEqual([["d0", "d1"], ["d2", "+6"], ["r"]]);
  });

  it("stands +N on the free place of a line with one station, else where the last unrelayed line ends", () => {
    // Three lines are taken (a alone, two relayed), so the three unlinked people are the +N, which
    // takes the free place beside a.
    const free = planLanes(
      [me, peer("a"), peer("r1"), peer("r2"), peer("b"), peer("c"), peer("d")],
      [edge("a", "direct"), edge("r1", "relayed"), edge("r2", "relayed")],
      "me",
    );
    expect(free.map(held)).toEqual([["a", "+3"], ["r1"], ["r2"]]);
    const full = planLanes(
      [me, ...Array.from({ length: 8 }, (_unused, index) => peer(`p${index}`))],
      Array.from({ length: 8 }, (_unused, index) => edge(`p${index}`, "direct")),
      "me",
    );
    expect(full.map(held)).toEqual([["p0", "p1"], ["p2", "p3"], ["p4", "+3"]]);
  });

  it("counts every person it does not draw, for any crowd", () => {
    for (const count of [0, 1, 2, 5, 6, 7, 8, 20, 34, 50, 60]) {
      const people = Array.from({ length: count }, (_unused, index) => peer(`p${index}`));
      const edges = people.flatMap((node, index) =>
        index % 3 === 0 ? [edge(node.id, "direct")] : index % 3 === 1 ? [edge(node.id, "relayed")] : [],
      );
      const lanes = planLanes([me, ...people], edges, "me");
      const stations = lanes.flatMap((lane) => lane.stations);
      expect(lanes.length).toBeLessThanOrEqual(3);
      expect(stations.length).toBeLessThanOrEqual(6);
      const drawn = stations.filter((station) => station.kind === "person").length;
      const more = stations.find((station) => station.kind === "more");
      expect(drawn + (more?.kind === "more" ? more.count : 0)).toBe(count);
      // Nobody twice.
      const ids = stations.flatMap((station) => (station.kind === "person" ? [station.node.id] : []));
      expect(new Set(ids).size).toBe(ids.length);
      // The lines take the slots 0 to 2 once each.
      expect(new Set(lanes.map((lane) => lane.index)).size).toBe(lanes.length);
    }
  });

  it("stops a line's pulse at its farthest live station", () => {
    const lanes = planLanes(
      [me, peer("a"), peer("b"), peer("c")],
      [edge("a", "direct", true), edge("b", "direct", false), edge("c", "relayed", true)],
      "me",
    );
    expect(lanes.map((lane) => [lane.path, lane.liveX])).toEqual([
      ["direct", 128],
      ["relayed", 196],
    ]);
  });
});

describe("Night's station signs", () => {
  it("prints a person's first name, cut with an ellipsis when it is long", () => {
    expect(stationSign(peer("Aiko Tanaka"))).toBe("Aiko");
    expect(stationSign(peer("Maximilian-Alexander Featherstonehaugh"))).toBe("Maximili\u2026");
    expect(stationSign(peer("0e1eedbf0d1e"))).toBe("0e1eedbf\u2026");
  });

  it("keeps both ends of a device's, so two devices are told apart by the tail", () => {
    const a = stationSign(device("Device generation 2, ed5c016c0627"));
    const b = stationSign(device("Device generation 2, afeef69f019d"));
    expect(a).not.toBe(b);
    expect(a.endsWith("0627")).toBe(true);
  });
});

describe("Night's link map", () => {
  it("centres the local device for small and crowded static maps without changing voice transit", () => {
    for (const count of [0, 4, 12, 60]) {
      const html = render(<LinkMap nodes={[me, ...Array.from({ length: count }, (_, i) => peer(String(i)))]}
        edges={[]} layout="centre" />);
      const self = findAll(parseMarkup(html), { "data-part": "self-ring" })[0];
      expect(self.attrs.cx).toBe("120"); expect(self.attrs.cy).toBe("84");
      expect(html).not.toContain('data-part="pulse"');
    }
    const voice = render(<LinkMap nodes={[me, peer("Aiko")]} edges={[edge("Aiko", "direct", true)]} layout="ring" />);
    expect(findAll(parseMarkup(voice), { "data-part": "self-ring" })[0].attrs.cx).toBe("22");
  });
  const nodes = [
    me,
    peer("Aiko", { path: "direct", detail: "37 ms" }),
    peer("Sofia", { path: "relayed" }),
    peer("Mert"),
    device("Laptop", { state: "active" }),
  ];
  const edges = [edge("Aiko", "direct"), edge("Sofia", "relayed"), edge("Laptop", null)];

  it("reads everyone aloud with how they are reached, and the figure the panel shows", () => {
    const html = render(<LinkMap nodes={nodes} edges={edges} />);
    const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
    expect(facts.children.map(textContent)).toEqual([
      "You",
      "Aiko, direct, 37 ms",
      "Sofia, relayed",
      "Mert, online, no live link",
      "Laptop, your device",
    ]);
  });

  it("reads them in Turkish", () => {
    const html = render(<LinkMap nodes={nodes} edges={edges} />, "tr");
    const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
    expect(facts.children.map(textContent)).toEqual([
      "You",
      "Aiko, do\u011frudan, 37 ms",
      "Sofia, sunucu üzerinden",
      "Mert, \u00e7evrimi\u00e7i, canl\u0131 ba\u011flant\u0131 yok",
      "Laptop, senin cihaz\u0131n",
    ]);
  });

  it("does not read a peer that just left (held in place, dimmed)", () => {
    const html = render(<LinkMap nodes={[me, peer("Gone", { state: "inactive" }), peer("Here")]} edges={[]} />);
    const facts = findAll(parseMarkup(html), { "data-scope": "visually-hidden", "data-part": "root" })[0];
    expect(facts.children.map(textContent)).toEqual(["You", "Here, online, no live link"]);
  });

  it("carries the reader's own state to its node, so a reader hiding its status is dimmed", () => {
    const selfOf = (html: string) =>
      findAll(parseMarkup(html), { "data-scope": "link-map", "data-part": "node", "data-kind": "self" })[0];
    expect(selfOf(render(<LinkMap nodes={[me, peer("Mert")]} edges={[]} />)).attrs["data-state"]).toBeUndefined();
    const hidden = render(<LinkMap nodes={[{ ...me, state: "inactive" }, peer("Mert")]} edges={[]} />);
    expect(selfOf(hidden).attrs["data-state"]).toBe("inactive");
  });

  it("draws a station for a person who is here, on a line of its own path", () => {
    const html = render(<LinkMap nodes={[me, peer("Mert")]} edges={[]} />);
    const root = parseMarkup(html);
    expect(findAll(root, { "data-scope": "link-map", "data-part": "line" }).map((line) => line.attrs["data-path"])).toEqual([
      "none",
    ]);
    const stations = findAll(root, { "data-scope": "link-map", "data-part": "node", "data-kind": "peer" });
    expect(stations.map((station) => station.attrs["data-path"])).toEqual(["none"]);
  });
});
