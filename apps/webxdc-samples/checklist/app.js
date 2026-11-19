// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Checklist: a shared list built from operations. It uses only the standard
// webxdc API; `update.yappers.sender` is read when a Yappers host provides it
// and the payload's own fields are the fallback for any standard host.

import {
  createAdd,
  createCheck,
  createRemove,
  displayName,
  initialState,
  reduce,
  visibleItems,
} from "./logic.js";

const COPY = {
  en: {
    title: "Checklist",
    subtitle: "Shared with everyone in this chat.",
    placeholder: "What needs doing?",
    add: "Add",
    addLabel: "New item",
    empty: "Nothing yet. Add the first item.",
    count: (count) => (count === 1 ? "1 item" : `${count} items`),
    addedBy: (name) => `Added by ${name || "someone"}`,
    checkedBy: (name) => `Checked by ${name || "someone"}`,
    remove: (text) => `Remove ${text}`,
    check: (text) => `Mark ${text} as done`,
    readOnly: "This chat is read only here.",
    sendFailed: "That change could not be sent. Try again.",
    preview: "Preview — open this app in Yappers to share the list.",
    you: "You",
  },
  tr: {
    title: "Yapılacaklar",
    subtitle: "Bu sohbetteki herkesle paylaşılır.",
    placeholder: "Ne yapılmalı?",
    add: "Ekle",
    addLabel: "Yeni madde",
    empty: "Henüz bir şey yok. İlk maddeyi ekle.",
    count: (count) => `${count} madde`,
    addedBy: (name) => `${name || "biri"} ekledi`,
    checkedBy: (name) => `${name || "biri"} işaretledi`,
    remove: (text) => `${text} maddesini kaldır`,
    check: (text) => `${text} maddesini tamamlandı olarak işaretle`,
    readOnly: "Bu sohbet burada salt okunur.",
    sendFailed: "Bu değişiklik gönderilemedi. Tekrar dene.",
    preview: "Önizleme — listeyi paylaşmak için bu uygulamayı Yappers'ta aç.",
    you: "Sen",
  },
};

const locale = (navigator.language || "en").toLowerCase().startsWith("tr") ? "tr" : "en";
const text = COPY[locale];
const live = Boolean(window.webxdc);
const host = window.webxdc ?? previewHost();

document.documentElement.lang = locale;
document.title = text.title;

const identity = {
  addr: host.selfAddr || "local",
  name: host.selfName || text.you,
};
const canWrite = host.yappers ? host.yappers.canWrite !== false : true;

let state = initialState();
if (!live) seedPreview();

const title = document.getElementById("title");
const subtitle = document.getElementById("subtitle");
const preview = document.getElementById("preview");
const form = document.getElementById("add-form");
const input = document.getElementById("new-item");
const addButton = document.getElementById("add-button");
const addLabel = document.getElementById("add-label");
const status = document.getElementById("status");
const list = document.getElementById("list");
const empty = document.getElementById("empty");

title.textContent = text.title;
subtitle.textContent = text.subtitle;
input.placeholder = text.placeholder;
addLabel.textContent = text.addLabel;
addButton.textContent = text.add;
preview.textContent = text.preview;
preview.hidden = live;
input.disabled = !canWrite;
addButton.disabled = !canWrite;
if (!canWrite) status.textContent = text.readOnly;

function element(tag, className, content) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (content !== undefined) node.textContent = content;
  return node;
}

function render() {
  const items = visibleItems(state);
  list.replaceChildren(
    ...items.map((item) => {
      const row = element("li", "item");
      const label = element("label", "check");
      const checkbox = element("input");
      checkbox.type = "checkbox";
      checkbox.checked = item.checked;
      checkbox.disabled = !canWrite;
      checkbox.setAttribute("aria-label", text.check(item.text));
      checkbox.addEventListener("change", () => send(createCheck(item.id, checkbox.checked, identity)));
      const name = element("span", "text", item.text);
      if (item.checked) name.classList.add("done");
      label.append(checkbox, name);

      const meta = element(
        "span",
        "meta",
        text.addedBy(displayName(item.addedBy, item.addedByAddr)),
      );
      if (item.checked) {
        meta.append(
          " · ",
          element("span", "", text.checkedBy(displayName(item.checkedBy, item.checkedByAddr))),
        );
      }

      const remove = element("button", "remove", "×");
      remove.type = "button";
      remove.disabled = !canWrite;
      remove.setAttribute("aria-label", text.remove(item.text));
      remove.addEventListener("click", () => send(createRemove(item.id, identity)));

      row.append(label, meta, remove);
      return row;
    }),
  );
  empty.hidden = items.length > 0;
  empty.textContent = text.empty;
  if (canWrite) status.textContent = text.count(items.length);
}

function send(operation) {
  if (!canWrite) return false;
  try {
    host.sendUpdate(operation, `${identity.name} · ${text.title}`);
  } catch (_) {
    status.textContent = text.sendFailed;
    return false;
  }
  state = reduce(state, {
    payload: operation,
    yappers: { sender: { addr: identity.addr } },
  });
  render();
  return true;
}

form.addEventListener("submit", (event) => {
  event.preventDefault();
  const value = input.value.trim();
  if (!value || !canWrite) return;
  if (send(createAdd(value, identity))) {
    input.value = "";
    input.focus();
  }
});

// A replay can deliver thousands of updates in one turn; paint once per frame
// so the work stays linear in the history size.
let pendingFrame = null;
function scheduleRender() {
  if (pendingFrame !== null) return;
  pendingFrame = requestAnimationFrame(() => {
    pendingFrame = null;
    render();
  });
}

// The sequence is the author's, not this receiver's arrival order, so an
// update with a lower sequence can still be new. The reducer applies every
// operation idempotently; duplicate delivery changes nothing.
host.setUpdateListener((update) => {
  state = reduce(state, update);
  scheduleRender();
});

render();

function previewHost() {
  return {
    selfAddr: "preview-you",
    selfName: "",
    yappers: { api: 1, context: "dm", canWrite: true },
    sendUpdate() {},
    setUpdateListener() {
      return Promise.resolve();
    },
  };
}

function seedPreview() {
  const now = Date.now() - 60_000;
  const ada = { addr: "preview-ada", name: "Ada" };
  const emre = { addr: "preview-emre", name: "Emre" };
  const first = createAdd("Book the community room", ada, now);
  const second = createAdd("Bring the projector", emre, now + 1);
  state = reduce(state, { payload: first, yappers: { sender: { addr: ada.addr } } });
  state = reduce(state, { payload: second, yappers: { sender: { addr: emre.addr } } });
  state = reduce(state, {
    payload: createCheck(first.id, true, identity, now + 2),
    yappers: { sender: { addr: identity.addr } },
  });
}
