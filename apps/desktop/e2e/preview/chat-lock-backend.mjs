// Mocks the chat lock (#173): the eight commands of `src/bridge/chatLockBridge.ts` and the
// `chat-lock-changed` event. The URL picks the preview's starting point:
//
//   ?scenario=chat-lock          Windows Hello available; Aiko's DM starts locked
//   ?scenario=chat-lock-gate     no platform prompt; the app password opens it
//   ?scenario=chat-lock-hidden   Aiko's DM locked, a secret code set, the entry hidden
//
// Reads of a locked DM or group are redacted exactly as the host does while the session is
// closed; the Locked view (session open) reads normally.

import { accountId } from "./ids.mjs";

const COMMANDS = [
  "chat_lock_status",
  "chat_lock_touch",
  "chat_lock_open",
  "chat_lock_open_with_code",
  "chat_lock_close",
  "chat_lock_set",
  "chat_lock_set_code",
  "chat_lock_set_entry_hidden",
  "chat_lock_reset_code",
];

export const PREVIEW_CHAT_LOCK_CODE = "kilit-1234";
export const PREVIEW_CHAT_LOCK_PASSWORD = "hub-preview";

function strip(message) {
  return { ...message, text: "", editedAtMs: null, mentionsMe: false, replyTo: null, attachments: [], reactions: [] };
}

export function createChatLockBackend({ emit, scenario = "chat-lock", now = () => Date.now() }) {
  const hidden = scenario === "chat-lock-hidden";
  const noPrompt = scenario === "chat-lock-gate";
  const deviceAuth = !noPrompt;
  const appPassword = noPrompt;
  const state = {
    targets: new Set([`dm:${accountId("aiko")}`]),
    entryHidden: hidden,
    code: hidden ? PREVIEW_CHAT_LOCK_CODE : null,
    session: false,
    seq: 1,
  };

  function status() {
    const entryVisible = state.targets.size > 0 && !state.entryHidden;
    return {
      canLock: deviceAuth || appPassword,
      deviceAuth,
      appPassword,
      entryVisible,
      entryUnread: state.entryHidden ? null : state.targets.size,
      codeSet: state.code !== null,
      locked: [...state.targets],
      sessionOpen: state.session,
      seq: state.seq,
    };
  }
  function changed() {
    state.seq += 1;
    const next = status();
    emit("chat-lock-changed", next);
    return next;
  }
  function session() {
    return {
      status: status(),
      chats: [...state.targets].map((target) => target.startsWith("room:") ? `group:${target.slice(5)}` : `dm:${target.slice(3)}`),
      entryHidden: state.entryHidden,
    };
  }
  function refuse(code) {
    throw { code };
  }
  function keyOf(args) {
    const chat = String(args.chat ?? "");
    if (chat.startsWith("dm:")) return `dm:${chat.slice(3)}`;
    if (chat.startsWith("group:")) return `room:${chat.slice(6)}`;
    refuse("invalid_account_id");
  }

  const commands = {
    chat_lock_status: () => status(),
    chat_lock_touch: () => undefined,
    chat_lock_open(args) {
      if (!state.session) {
        if (!args.copy?.usePassword && deviceAuth) state.session = true;
        else if (appPassword) {
          if (args.password === null || args.password === undefined) refuse("chat_lock_cancelled");
          if (args.password !== PREVIEW_CHAT_LOCK_PASSWORD) refuse("app_password_wrong");
          state.session = true;
        } else refuse("chat_lock_unavailable");
      }
      changed();
      return session();
    },
    chat_lock_open_with_code(args) {
      if (state.code === null || args.code !== state.code) refuse("chat_lock_no_match");
      state.session = true;
      changed();
      return session();
    },
    chat_lock_close() {
      state.session = false;
      return changed();
    },
    chat_lock_set(args) {
      if (args.locked && !state.session && !deviceAuth && !appPassword) refuse("chat_lock_unavailable");
      if (args.locked) state.targets.add(keyOf(args));
      else state.targets.delete(keyOf(args));
      return changed();
    },
    chat_lock_set_code(args) {
      if (!state.session) refuse("chat_locked");
      if (args.code === null) {
        state.code = null;
        state.entryHidden = false;
      } else if (Array.from(String(args.code)).length < 4) refuse("chat_lock_code_invalid");
      else state.code = String(args.code);
      changed();
      return session();
    },
    chat_lock_set_entry_hidden(args) {
      if (!state.session) refuse("chat_locked");
      if (args.hidden && state.code === null) refuse("chat_lock_code_invalid");
      state.entryHidden = args.hidden === true;
      changed();
      return session();
    },
    chat_lock_reset_code() {
      if (!state.session) {
        if (deviceAuth) state.session = true;
        else if (appPassword) state.session = true;
        else refuse("chat_lock_unavailable");
      }
      state.code = null;
      state.entryHidden = false;
      return changed();
    },
  };

  function lockedPage(targetId) {
    return state.targets.has(targetId) && !state.session;
  }

  /** Marks a DM page, and strips its content while its chat is locked and the view is closed. */
  function applyConversation(peer, page) {
    if (page === null || page === undefined) return page;
    const locked = lockedPage(`dm:${peer}`);
    return {
      ...page,
      locked,
      messages: locked ? page.messages.map(strip) : page.messages.map((message) => ({ ...message, mentionsMe: false })),
    };
  }
  function applySummaryRows(rows) {
    return rows.map((row) => row.page === null ? row : { ...row, page: applyConversation(row.peerAccountId, row.page) });
  }
  function applyGroup(info) {
    return info === null || info === undefined ? info : { ...info, locked: lockedPage(`room:${info.groupId}`) };
  }
  function applyGroups(groups) {
    return groups.map(applyGroup);
  }
  function applyChannelPage(spaceId, page) {
    if (page === null || page === undefined) return page;
    const locked = lockedPage(`room:${spaceId}`);
    return {
      ...page,
      locked,
      messages: locked
        ? page.messages.map((message) => ({ ...message, content: { kind: "locked" }, reactions: [], pinned: false, replyTo: null, mentionsMe: false }))
        : page.messages.map((message) => ({ ...message, mentionsMe: false })),
    };
  }

  return {
    handles: (command) => COMMANDS.includes(command),
    invoke: (command, args) => commands[command](args ?? {}),
    applyConversation,
    applySummaryRows,
    applyGroup,
    applyGroups,
    applyChannelPage,
    lockedPage,
  };
}
