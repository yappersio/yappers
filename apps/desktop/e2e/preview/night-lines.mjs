import assert from "node:assert/strict";

// Runs in the page so the audit measures the rendered CSS, including phone touch targets.
function readGeometry() {
  const select = (scope, part) => `[data-scope="${scope}"][data-part="${part}"]`;
  const visible = (element) => element.checkVisibility();
  const zoom = Number(getComputedStyle(document.documentElement).zoom);
  const box = (element, pseudo) => {
    const bounds = element.getBoundingClientRect();
    const rect = { x: bounds.x / zoom, y: bounds.y / zoom,
      width: bounds.width / zoom, height: bounds.height / zoom };
    if (!pseudo) return { x: rect.x, y: rect.y, w: rect.width, h: rect.height };
    const css = getComputedStyle(element, pseudo);
    const length = (value, size) => value.endsWith("%")
      ? parseFloat(value) * size / 100 : parseFloat(value);
    return {
      x: rect.x + length(css.left, rect.width) + parseFloat(css.marginLeft),
      y: rect.y + length(css.top, rect.height) + parseFloat(css.marginTop),
      w: parseFloat(css.width), h: parseFloat(css.height),
      stroke: parseFloat(css.borderLeftWidth), content: css.content,
    };
  };
  return [...document.querySelectorAll(select("channel-list", "root"))]
    .filter(visible).map((list) => {
      const sections = [...list.querySelectorAll(select("channel-list", "category"))];
      return sections.map((section) => ({
        track: box(section, "::before"),
        stations: [...section.querySelectorAll(
          `${select("channel-row", "link")}, ${select("voice-channel", "row")}`,
        )].filter(visible).map((row) => ({
          name: row.textContent.trim(), row: box(row),
          stop: box(row, row.dataset.scope === "channel-row" ? "::before" : "::after"),
        })),
        rosters: [...section.querySelectorAll(select("voice-channel", "participants"))]
          .filter(visible).map((roster) => ({
            branch: box(roster, "::before"),
            channel: box(roster.previousElementSibling),
            avatars: [...roster.querySelectorAll(select("avatar", "root"))].map((avatar) => ({
              box: box(avatar), row: box(avatar.parentElement),
            })),
          })),
      }));
    });
}

export async function auditNightLines(page) {
  const lists = await page.evaluate(readGeometry);
  assert.ok(lists.length, "Night channel list must be visible");
  let stations = 0, avatars = 0;
  const near = (a, b, label) => assert.ok(Math.abs(a - b) <= 0.5, `${label}: ${a} / ${b}`);
  const intersects = (a, b) => a.x < b.x + b.w && a.x + a.w > b.x
    && a.y < b.y + b.h && a.y + a.h > b.y;
  for (const sections of lists) {
    for (const [index, { track, stations: stops, rosters }] of sections.entries()) {
      assert.notEqual(track.content, "none", "A section must own its track");
      const centre = track.x + track.w / 2;
      if (index) {
        const previous = sections[index - 1].track;
        near(previous.y + previous.h, track.y, "category join");
        near(previous.x + previous.w / 2, centre, "category alignment");
      }
      for (const { name, row, stop } of stops) {
        near(stop.x + stop.w / 2, centre, `${name}: station on track`);
        near(stop.y + stop.h / 2, row.y + row.h / 2, `${name}: row centre`);
        assert.ok(stop.y + stop.h / 2 >= track.y
          && stop.y + stop.h / 2 <= track.y + track.h + 0.5, `${name}: track coverage`);
        assert.deepEqual([stop.w, stop.h, stop.stroke], [12, 12, 2], `${name}: uniform station`);
        for (const value of [stop.x, stop.y, track.x, track.y, track.w]) {
          assert.ok(Math.abs(value - Math.round(value)) < 0.01, `${name}: fractional pixel`);
        }
        stations++;
      }
      for (const { branch, channel, avatars: riders } of rosters) {
        near(branch.x, centre, "branch joins main track");
        near(branch.y, channel.y + channel.h / 2, "branch joins voice station");
        const last = riders.at(-1).row;
        near(branch.y + branch.h, last.y + last.h / 2, "branch ends beside last rider");
        for (const [i, { box, row }] of riders.entries()) {
          assert.ok(!intersects(box, track) && !intersects(box, branch), "Avatar intersects line");
          near(box.y + box.h / 2, row.y + row.h / 2, "avatar centred in row");
          if (i) near(box.y - riders[i - 1].box.y, 28, "even avatar spacing");
          avatars++;
        }
      }
    }
  }
  return { stations, avatars, sections: lists.reduce((sum, list) => sum + list.length, 0) };
}
