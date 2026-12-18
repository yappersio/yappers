// The host's webxdc API (note 33, S2). The dynamic prelude runs first and
// leaves `window.__WEBXDC_INITIAL__`; this file installs the standard surface,
// the read-only `webxdc.yappers` extension and the encrypted-storage shim.
// Nothing here talks to the network: every message goes to wry's one bridge.

(function () {
  "use strict";

  var initial = window.__WEBXDC_INITIAL__;
  if (!initial) return;

  var encoder = new TextEncoder();
  var HEARTBEAT_MS = 1000;

  function byteLength(value) {
    return encoder.encode(value).length;
  }

  function post(message) {
    var text = JSON.stringify(message);
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(text);
    }
  }

  function quotaBytes(data) {
    var total = 0;
    for (var key in data) {
      if (Object.prototype.hasOwnProperty.call(data, key)) {
        total += byteLength(key) + byteLength(data[key]);
      }
    }
    return total;
  }

  function makeShim(seed, persisted) {
    var data = Object.create(null);
    for (var seedKey in seed) {
      if (Object.prototype.hasOwnProperty.call(seed, seedKey)) {
        data[seedKey] = String(seed[seedKey]);
      }
    }
    function keys() {
      return Object.keys(data);
    }
    function changed(message) {
      if (persisted) post(message);
    }
    return {
      get length() {
        return keys().length;
      },
      key: function (index) {
        var list = keys();
        var position = Number(index);
        if (!Number.isInteger(position) || position < 0 || position >= list.length) {
          return null;
        }
        return list[position];
      },
      getItem: function (key) {
        key = String(key);
        return Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null;
      },
      setItem: function (key, value) {
        key = String(key);
        value = String(value);
        if (byteLength(key) > 256 || byteLength(value) > 65536) {
          throw new Error("webxdc storage entry exceeds its size limit");
        }
        var next = Object.create(null);
        for (var existing in data) {
          if (Object.prototype.hasOwnProperty.call(data, existing)) {
            next[existing] = data[existing];
          }
        }
        next[key] = value;
        if (quotaBytes(next) > initial.storageQuotaBytes) {
          throw new Error("webxdc storage quota exceeded");
        }
        data = next;
        changed({ type: "storage", op: "set", key: key, value: value });
      },
      removeItem: function (key) {
        key = String(key);
        if (!Object.prototype.hasOwnProperty.call(data, key)) return;
        delete data[key];
        changed({ type: "storage", op: "delete", key: key });
      },
      clear: function () {
        data = Object.create(null);
        changed({ type: "storage", op: "clear" });
      }
    };
  }

  var localStorageShim = makeShim(initial.local || Object.create(null), true);
  var sessionStorageShim = makeShim(Object.create(null), false);

  function installStorage(name, value) {
    try {
      Object.defineProperty(window, name, {
        configurable: false,
        enumerable: true,
        value: value
      });
    } catch (_) {
      try {
        Object.defineProperty(Window.prototype, name, {
          configurable: true,
          enumerable: true,
          value: value
        });
      } catch (_) {}
    }
  }

  installStorage("localStorage", localStorageShim);
  installStorage("sessionStorage", sessionStorageShim);

  // Every accepted update is a log entry, so a burst queues in order instead
  // of overwriting. The queue is bounded, and its pace matches the host's
  // token bucket (20 at once, then one a second) with a little timer headroom,
  // so the host never rate-drops an update the page already accepted.
  var MAX_QUEUED_UPDATES = 200;
  var MAX_QUEUED_BYTES = 2 * 1024 * 1024;
  var SEND_BURST = 20;
  var SEND_SPACING_MS = 1100;
  var queued = [];
  var queuedBytes = 0;
  var tokens = SEND_BURST;
  var tokenTime = Date.now();
  var timer = null;
  var acceptedEdits = 0;
  var postedUpdates = 0;
  // Set by the host's idle-reclaim check just before closing; new edits are refused while set.
  var reclaimLock = null;

  function refillTokens(now) {
    if (tokens >= SEND_BURST) {
      tokenTime = now;
      return;
    }
    var gained = Math.floor((now - tokenTime) / SEND_SPACING_MS);
    if (gained <= 0) return;
    tokens = Math.min(SEND_BURST, tokens + gained);
    tokenTime += gained * SEND_SPACING_MS;
  }

  function pump() {
    timer = null;
    var now = Date.now();
    refillTokens(now);
    while (queued.length > 0 && tokens >= 1) {
      tokens -= 1;
      var entry = queued.shift();
      queuedBytes -= entry.bytes;
      var message = {
        type: "send-update",
        payload: entry.payload,
        summary: entry.summary
      };
      if (entry.checkpoint) message.checkpoint = true;
      post(message);
      postedUpdates += 1;
    }
    if (queued.length > 0) {
      timer = setTimeout(
        pump,
        Math.max(0, tokenTime + SEND_SPACING_MS - Date.now())
      );
    }
  }

  function sendUpdate(update, description) {
    enqueueUpdate(update, description, false);
  }

  // A checkpoint (`webxdc.yappers.sendCheckpoint`): the update, with this device's later ones,
  // is the whole state the app needs from this device, so the host releases every earlier
  // update of this device and its share of the Yapp is free again. Never refused for space.
  function sendCheckpoint(update, description) {
    enqueueUpdate(update, description, true);
  }

  function enqueueUpdate(update, description, checkpoint) {
    if (!initial.canWrite) return;
    if (reclaimLock !== null) {
      throw new Error("webxdc sendUpdate is unavailable while the app is closing");
    }
    var text;
    try {
      text = JSON.stringify(update);
    } catch (_) {
      throw new Error("webxdc update is not JSON serializable");
    }
    if (typeof text !== "string") {
      throw new Error("webxdc update is not JSON serializable");
    }
    if (byteLength(text) > 16000) {
      throw new Error("webxdc update exceeds sendUpdateMaxSize");
    }
    var summary = typeof description === "string" ? description.slice(0, 1000) : "";
    var entry = {
      payload: JSON.parse(text),
      summary: summary,
      checkpoint: checkpoint === true,
      bytes: byteLength(text) + byteLength(summary)
    };
    if (
      queued.length >= MAX_QUEUED_UPDATES ||
      queuedBytes + entry.bytes > MAX_QUEUED_BYTES
    ) {
      throw new Error("webxdc sendUpdate queue is full");
    }
    queued.push(entry);
    queuedBytes += entry.bytes;
    acceptedEdits += 1;
    if (timer === null) pump();
  }

  function queueState(id, idle, locked) {
    post({
      type: "reclaim-state",
      id: id,
      idle: idle,
      locked: locked,
      edits: acceptedEdits,
      posted: postedUpdates
    });
  }

  // Reclaim asks twice: first whether the send queue is empty (no lock), then to lock the page
  // if no edit was accepted since that snapshot. Any edit between the two makes the lock fail
  // and stays queued; once locked, new updates throw instead of being accepted and lost.
  function reclaimSnapshot(id) {
    queueState(id, queued.length === 0 && timer === null, false);
  }

  function reclaimLockAt(id, edits) {
    if (
      reclaimLock !== null ||
      queued.length > 0 ||
      timer !== null ||
      acceptedEdits !== edits
    ) {
      queueState(id, false, false);
      return;
    }
    reclaimLock = id;
    queueState(id, true, true);
  }

  function reclaimCancel(id) {
    if (reclaimLock === id) reclaimLock = null;
  }

  // Every update this page has received, in host serial order. The host
  // delivers nothing until the app's first `setUpdateListener(listener,
  // serial)`, then the stored updates after `serial` (standard webxdc; 0, the
  // default, is all) and every live one after them: an app that keeps its own
  // snapshot in storage passes its newest applied serial and gets only the
  // tail, one that keeps none rebuilds from 0. A later `setUpdateListener`
  // replays from what this page received.
  var received = [];
  var replayAsked = false;
  var latestReceived = 0;
  var listener = null;
  var listenerGeneration = 0;
  var flushing = false;
  // The newest serial handed to the listener. A serial at or below it is never
  // handed again, so a snapshot row and its live delivery apply once.
  var highestDelivered = 0;

  function serialOf(update) {
    return update && typeof update.serial === "number" ? update.serial : 0;
  }

  function remember(update) {
    var serial = serialOf(update);
    if (serial <= latestReceived) return false;
    latestReceived = serial;
    received.push(update);
    return true;
  }

  function deliver(update) {
    var serial = serialOf(update);
    if (listener === null || serial <= highestDelivered) return;
    highestDelivered = serial;
    try {
      listener(update);
    } catch (_) {}
  }

  function setUpdateListener(callback, serial) {
    if (typeof callback !== "function") {
      throw new TypeError("webxdc.setUpdateListener needs a function");
    }
    var start = Number(serial);
    listener = callback;
    highestDelivered = Number.isInteger(start) && start > 0 ? start : 0;
    if (!replayAsked) {
      replayAsked = true;
      post({ type: "replay", after: highestDelivered });
    }
    listenerGeneration += 1;
    var generation = listenerGeneration;
    flushing = true;
    setTimeout(function () {
      if (generation !== listenerGeneration) return;
      // A live update that arrives before this runs is remembered and handed
      // here, after every older one.
      for (var index = 0; index < received.length; index += 1) {
        deliver(received[index]);
      }
      flushing = false;
    }, 0);
    return Promise.resolve();
  }

  function receiveUpdate(update) {
    if (!remember(update)) return;
    if (!flushing) deliver(update);
  }

  // Realtime (note 33, S7): one channel at a time, joined on the first call.
  // Frames are bytes, at most 128,000 each; the host drops what it cannot
  // send or deliver at once, and nothing is kept for later.
  var REALTIME_MAX_BYTES = 128000;
  var realtimeChannel = null;
  var realtimeListener = null;

  function toBase64(bytes) {
    var text = "";
    for (var index = 0; index < bytes.length; index += 0x8000) {
      text += String.fromCharCode.apply(null, bytes.subarray(index, index + 0x8000));
    }
    return btoa(text);
  }

  function fromBase64(data) {
    var text = atob(data);
    var bytes = new Uint8Array(text.length);
    for (var index = 0; index < text.length; index += 1) {
      bytes[index] = text.charCodeAt(index);
    }
    return bytes;
  }

  // The channel's `joined` (a Yappers addition) settles once the host
  // answered the join: it resolves when the channel is live, and rejects
  // with a `RealtimeRefused` error whose `reason` says why not --
  // "unsupported" (a group text channel's app has no live session),
  // "busy" (this device is in a call), "full" (the live session is at its
  // capacity) or "unavailable" (no network, a locked chat). A refused
  // channel is left; joining again may be tried later.
  var REALTIME_REASONS = ["unsupported", "busy", "full", "unavailable"];
  var realtimeSettle = null;

  function joinRealtimeChannel() {
    if (realtimeChannel !== null) {
      throw new Error("webxdc realtime channel is already joined");
    }
    var left = false;
    var settle = null;
    var joined = new Promise(function (resolve, reject) {
      settle = { resolve: resolve, reject: reject };
    });
    // An app that never awaits `joined` must not see an unhandled rejection.
    joined.catch(function () {});
    function leaveChannel() {
      left = true;
      if (realtimeChannel === channel) {
        realtimeChannel = null;
        realtimeListener = null;
        realtimeSettle = null;
      }
    }
    var channel = {
      joined: joined,
      setListener: function (listener) {
        if (left) return;
        realtimeListener = typeof listener === "function" ? listener : null;
      },
      send: function (data) {
        if (left) throw new Error("webxdc realtime channel was left");
        if (!(data instanceof Uint8Array)) {
          throw new TypeError("webxdc realtime data must be a Uint8Array");
        }
        if (data.length > REALTIME_MAX_BYTES) {
          throw new Error("webxdc realtime data exceeds 128000 bytes");
        }
        post({ type: "realtime-send", data: toBase64(data) });
      },
      leave: function () {
        if (left) return;
        leaveChannel();
        post({ type: "realtime-leave" });
      }
    };
    channel = Object.freeze(channel);
    realtimeChannel = channel;
    realtimeSettle = function (reason) {
      realtimeSettle = null;
      if (reason === null) {
        settle.resolve();
        return;
      }
      leaveChannel();
      var error = new Error("webxdc realtime channel refused: " + reason);
      error.name = "RealtimeRefused";
      error.reason = reason;
      settle.reject(error);
    };
    post({ type: "realtime-join" });
    return channel;
  }

  // The host's answer to the join: null when live, else a refusal reason.
  function realtimeJoined(reason) {
    if (realtimeSettle === null) return;
    var known = reason === null || REALTIME_REASONS.indexOf(reason) >= 0;
    realtimeSettle(known ? reason : "unavailable");
  }

  function receiveRealtime(data) {
    if (realtimeChannel === null || realtimeListener === null) return;
    var bytes;
    try {
      bytes = fromBase64(String(data));
    } catch (_) {
      return;
    }
    try {
      realtimeListener(bytes);
    } catch (_) {}
  }

  // Standard webxdc `sendToChat` and `importFiles`: local host requests with
  // one Promise each. Nothing here names a network origin or a file path; the
  // host stages the draft and returns only the files the person picked.
  var MAX_CHAT_TEXT_BYTES = 16000;
  var MAX_CHAT_FILE_BYTES = 32 * 1024 * 1024;
  var MAX_CHAT_FILE_NAME_BYTES = 255;
  var CHAT_FILE_PIECE_BYTES = 64 * 1024;
  var MAX_IMPORT_FILES = 8;
  var MAX_IMPORT_FILTERS = 32;
  var pendingChat = Object.create(null);

  function requestId() {
    var bytes = new Uint8Array(16);
    if (window.crypto && typeof window.crypto.getRandomValues === "function") {
      window.crypto.getRandomValues(bytes);
    } else {
      for (var index = 0; index < bytes.length; index += 1) {
        bytes[index] = Math.floor(Math.random() * 256);
      }
    }
    var id = "";
    for (var position = 0; position < bytes.length; position += 1) {
      id += (bytes[position] + 0x100).toString(16).slice(1);
    }
    return id;
  }

  function hasForbiddenControl(text) {
    for (var index = 0; index < text.length; index += 1) {
      var code = text.charCodeAt(index);
      if (code < 0x20 && code !== 0x09 && code !== 0x0a && code !== 0x0d) return true;
      if (code === 0x7f) return true;
    }
    return false;
  }

  function chatRequest(id) {
    var entry = pendingChat[id];
    if (!entry) return null;
    delete pendingChat[id];
    if (entry.files) delete streamedImports[id];
    if (entry.timeout) clearTimeout(entry.timeout);
    return entry;
  }

  function settleChat(id, error) {
    var entry = chatRequest(id);
    if (!entry) return;
    if (typeof error === "string" && error.length > 0) {
      entry.reject(new Error("webxdc.sendToChat refused: " + error));
    } else {
      entry.resolve();
    }
  }

  function sendToChat(message) {
    var text = "";
    var file = null;
    if (message && typeof message === "object") {
      if (typeof message.text === "string") text = message.text;
      else if (message.text !== undefined) {
        return Promise.reject(new TypeError("webxdc.sendToChat text must be a string"));
      }
      file = message.file === undefined ? null : message.file;
    } else {
      return Promise.reject(new TypeError("webxdc.sendToChat needs a message object"));
    }
    if (byteLength(text) > MAX_CHAT_TEXT_BYTES || hasForbiddenControl(text)) {
      return Promise.reject(new Error("webxdc.sendToChat text exceeds its limit"));
    }
    if (file === null) {
      if (text.length === 0) {
        return Promise.reject(new TypeError("webxdc.sendToChat needs text or a file"));
      }
      var onlyId = requestId();
      return new Promise(function (resolve, reject) {
        pendingChat[onlyId] = { resolve: resolve, reject: reject };
        try {
          post({ type: "send-to-chat", id: onlyId, text: text });
        } catch (error) {
          delete pendingChat[onlyId];
          reject(error);
        }
      });
    }
    if (typeof file !== "object" || file === null) {
      return Promise.reject(new TypeError("webxdc.sendToChat file must be an object"));
    }
    if (
      typeof file.name !== "string" ||
      file.name.length === 0 ||
      byteLength(file.name) > MAX_CHAT_FILE_NAME_BYTES ||
      hasForbiddenControl(file.name)
    ) {
      return Promise.reject(new TypeError("webxdc.sendToChat file.name is invalid"));
    }
    var hasBlob = file.blob !== undefined;
    var hasBase64 = file.base64 !== undefined;
    var hasPlainText = file.plainText !== undefined;
    if (Number(hasBlob) + Number(hasBase64) + Number(hasPlainText) !== 1) {
      return Promise.reject(
        new TypeError("webxdc.sendToChat file needs exactly one of blob, base64 or plainText")
      );
    }
    var bytes;
    try {
      if (hasPlainText) {
        if (typeof file.plainText !== "string") throw new TypeError("plainText must be a string");
        bytes = encoder.encode(file.plainText);
      } else if (hasBase64) {
        if (typeof file.base64 !== "string") throw new TypeError("base64 must be a string");
        bytes = fromBase64(file.base64);
      } else {
        if (typeof Blob === "undefined" || !(file.blob instanceof Blob)) {
          throw new TypeError("blob must be a Blob");
        }
        return file.blob.arrayBuffer().then(function (buffer) {
          return startChatFile(file.name, new Uint8Array(buffer), text);
        });
      }
    } catch (error) {
      return Promise.reject(error);
    }
    if (bytes.length > MAX_CHAT_FILE_BYTES) {
      return Promise.reject(new Error("webxdc.sendToChat file is too large"));
    }
    return startChatFile(file.name, bytes, text);
  }

  function startChatFile(name, bytes, text) {
    if (bytes.length > MAX_CHAT_FILE_BYTES) {
      return Promise.reject(new Error("webxdc.sendToChat file is too large"));
    }
    var id = requestId();
    return new Promise(function (resolve, reject) {
      pendingChat[id] = { resolve: resolve, reject: reject };
      try {
        if (bytes.length === 0) {
          post({
            type: "send-to-chat",
            id: id,
            text: text,
            name: name,
            size: 0,
            data: ""
          });
          return;
        }
        for (var offset = 0; offset < bytes.length; offset += CHAT_FILE_PIECE_BYTES) {
          var piece = bytes.subarray(offset, offset + CHAT_FILE_PIECE_BYTES);
          post({
            type: "send-to-chat",
            id: id,
            text: offset === 0 ? text : "",
            name: name,
            size: bytes.length,
            data: toBase64(piece)
          });
        }
      } catch (error) {
        delete pendingChat[id];
        reject(error);
      }
    });
  }

  function importFiles(filter) {
    if (typeof navigator !== "undefined" && navigator.userActivation &&
        navigator.userActivation.isActive === false) {
      return Promise.reject(new Error("webxdc.importFiles needs a user gesture"));
    }
    var named = filter === undefined ? {} : filter;
    if (typeof named !== "object" || named === null) {
      return Promise.reject(new TypeError("webxdc.importFiles filter must be an object"));
    }
    var mimeTypes = named.mimeTypes === undefined ? [] : named.mimeTypes;
    var extensions = named.extensions === undefined ? [] : named.extensions;
    if (!Array.isArray(mimeTypes) || !Array.isArray(extensions)) {
      return Promise.reject(new TypeError("webxdc.importFiles filters must be arrays"));
    }
    if (mimeTypes.length > MAX_IMPORT_FILTERS || extensions.length > MAX_IMPORT_FILTERS) {
      return Promise.reject(new Error("webxdc.importFiles filter is too long"));
    }
    for (var index = 0; index < extensions.length; index += 1) {
      if (typeof extensions[index] !== "string" || !/^\.[A-Za-z0-9]+$/.test(extensions[index])) {
        return Promise.reject(new TypeError("webxdc.importFiles extension is invalid"));
      }
    }
    for (var mime = 0; mime < mimeTypes.length; mime += 1) {
      if (typeof mimeTypes[mime] !== "string" ||
          !/^[A-Za-z0-9.+*-]+\/[A-Za-z0-9.+*-]+$/.test(mimeTypes[mime])) {
        return Promise.reject(new TypeError("webxdc.importFiles mime type is invalid"));
      }
    }
    var multiple = named.multiple === true;
    var id = requestId();
    return new Promise(function (resolve, reject) {
      pendingChat[id] = { resolve: resolve, reject: reject, files: true };
      try {
        armImportTimeout(id, 10 * 60 * 1000);
        post({
          type: "import-files",
          id: id,
          mimeTypes: mimeTypes,
          extensions: extensions,
          multiple: multiple
        });
      } catch (error) {
        chatRequest(id);
        reject(error);
      }
    });
  }

  // A desktop streams what the person picked: the names and sizes first, then the bytes in
  // pieces, each kept as a Blob part at once (the browser may hold those on disk), then the end.
  var streamedImports = Object.create(null);

  function armImportTimeout(id, ms) {
    var entry = pendingChat[id];
    if (entry.timeout) clearTimeout(entry.timeout);
    entry.timeout = setTimeout(function () {
      endImport(id, "webxdc_import_failed");
    }, ms);
  }

  function beginImport(id, files) {
    if (!pendingChat[id] || !pendingChat[id].files) return;
    if (streamedImports[id] || !Array.isArray(files) || !files.length || files.length > MAX_IMPORT_FILES) {
      return endImport(id, "webxdc_import_failed");
    }
    var held = [];
    for (var index = 0; index < files.length; index += 1) {
      var file = files[index];
      if (!file || typeof file.name !== "string" || typeof file.size !== "number" ||
          !Number.isSafeInteger(file.size) || file.size < 0) {
        return endImport(id, "webxdc_import_failed");
      }
      held.push({ name: file.name, size: file.size, got: 0, parts: [] });
    }
    streamedImports[id] = held;
    armImportTimeout(id, 45000);
  }

  function importChunk(id, index, data) {
    var held = streamedImports[id];
    if (!held) return;
    var file = held[index];
    if (!file || typeof data !== "string") return endImport(id, "webxdc_import_failed");
    try {
      var bytes = fromBase64(data);
      file.got += bytes.length;
      if (file.got > file.size) {
        settleImportFiles(id, [], "webxdc_import_failed");
        return;
      }
      file.parts.push(new Blob([bytes]));
      armImportTimeout(id, 45000);
      post({ type: "import-ack", id: id, index: index, received: file.got });
    } catch (_) {
      settleImportFiles(id, [], "webxdc_import_failed");
    }
  }

  function endImport(id, error) {
    var held = streamedImports[id];
    var entry = chatRequest(id);
    if (!entry) return;
    if (typeof error === "string" && error.length > 0) {
      entry.reject(new Error("webxdc.importFiles refused: " + error));
      return;
    }
    if (!held) return entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
    var picked = [];
    for (var index = 0; index < held.length; index += 1) {
      if (held[index].got !== held[index].size) {
        entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
        return;
      }
      try {
        picked.push(new File(held[index].parts, held[index].name));
      } catch (_) {
        return entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
      }
    }
    entry.resolve(picked);
  }

  function settleImportFiles(id, files, error) {
    var entry = chatRequest(id);
    if (!entry) return;
    if (typeof error === "string" && error.length > 0) {
      entry.reject(new Error("webxdc.importFiles refused: " + error));
      return;
    }
    if (!Array.isArray(files) || files.length > MAX_IMPORT_FILES) {
      return entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
    }
    var picked = [];
    for (var index = 0; index < files.length; index += 1) {
      var file = files[index];
      if (!file || typeof file.name !== "string" || typeof file.data !== "string") {
        return entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
      }
      try {
        picked.push(new File([fromBase64(file.data)], file.name));
      } catch (_) {
        return entry.reject(new Error("webxdc.importFiles refused: webxdc_import_failed"));
      }
    }
    entry.resolve(picked);
  }

  // Yapp host calls: `webxdc.host.call(method, params)` asks the bot that deployed this Yapp
  // and resolves with its JSON result, or rejects with a HostCallError whose `code` is one of
  // unknown_method, invalid_params, forbidden, rate_limited, host_unavailable, timeout or
  // internal. At most sixteen wait at once; the host checks everything again.
  var MAX_HOST_CALLS = 16;
  var MAX_HOST_PARAMS_JSON = 65536;
  var HOST_METHOD = /^[a-z0-9_.-]{1,32}$/;
  var HOST_CODES = ["unknown_method", "invalid_params", "forbidden", "rate_limited",
    "host_unavailable", "timeout", "internal"];
  var pendingHost = Object.create(null);
  var hostInFlight = 0;
  // The page's own visibility, through the getter taken before the app's code runs, so the app
  // cannot pretend to be shown. Unknown reads as hidden.
  var visibilityGetter = null;
  var reflectApply = typeof Reflect === "object" && Reflect !== null ? Reflect.apply : null;
  try {
    var visibilityDescriptor = Object.getOwnPropertyDescriptor(Document.prototype, "visibilityState");
    visibilityGetter = visibilityDescriptor && visibilityDescriptor.get;
  } catch (_) {}

  function pageVisible() {
    try {
      return typeof visibilityGetter === "function" && typeof reflectApply === "function" &&
        reflectApply(visibilityGetter, document, []) === "visible";
    } catch (_) {
      return false;
    }
  }

  function hostError(code) {
    var known = HOST_CODES.indexOf(code) >= 0 ? code : "internal";
    var error = new Error("webxdc.host.call refused: " + known);
    error.name = "HostCallError";
    error.code = known;
    return error;
  }

  function hostCall(method, params) {
    if (typeof method !== "string" || !HOST_METHOD.test(method)) {
      return Promise.reject(hostError("unknown_method"));
    }
    var json;
    try {
      json = JSON.stringify(params === undefined ? null : params);
    } catch (_) {
      return Promise.reject(hostError("invalid_params"));
    }
    if (typeof json !== "string" || json.length > MAX_HOST_PARAMS_JSON) {
      return Promise.reject(hostError("invalid_params"));
    }
    if (!pageVisible()) {
      return Promise.reject(hostError("host_unavailable"));
    }
    if (hostInFlight >= MAX_HOST_CALLS) {
      return Promise.reject(hostError("rate_limited"));
    }
    var id = requestId();
    hostInFlight += 1;
    return new Promise(function (resolve, reject) {
      pendingHost[id] = { resolve: resolve, reject: reject };
      post({ type: "host-call", id: id, method: method, params: json });
    });
  }

  function settleHostCall(id, ok, value) {
    var entry = pendingHost[id];
    if (!entry) return;
    delete pendingHost[id];
    hostInFlight -= 1;
    if (ok === true) {
      entry.resolve(value);
    } else {
      entry.reject(hostError(value));
    }
  }

  // Yapp reminders (`notify.rs`): `webxdc.notifications` exists only for a Yapp whose manifest
  // asks for `[yappers] permissions = ["notifications"]`. A reminder shows on this device alone at
  // `at` (Unix ms, UTC), even when the Yapp is closed; nothing goes on the network. Every call
  // resolves or rejects with a NotificationsError whose `code` is one of NOTIFY_CODES; the host
  // checks everything again. `permission` is what the Yapp had when it opened.
  var NOTIFY_CODES = ["not_granted", "notifications_off", "invalid_id", "invalid_time",
    "in_the_past", "too_far_ahead", "invalid_title", "title_too_long", "body_too_long",
    "too_many", "rate_limited", "unavailable"];
  var MAX_NOTIFY_CALLS = 16;
  var MAX_NOTIFY_ID_CHARS = 64;
  var MAX_NOTIFY_TITLE_CHARS = 64;
  var MAX_NOTIFY_BODY_CHARS = 200;
  var MAX_NOTIFY_AHEAD_MS = 366 * 24 * 60 * 60 * 1000;
  var pendingNotify = Object.create(null);
  var notifyInFlight = 0;

  function notifyError(code) {
    var known = NOTIFY_CODES.indexOf(code) >= 0 ? code : "unavailable";
    var error = new Error("webxdc.notifications refused: " + known);
    error.name = "NotificationsError";
    error.code = known;
    return error;
  }

  function charCount(text) {
    return Array.from(text).length;
  }

  function notifyCall(message) {
    if (notifyInFlight >= MAX_NOTIFY_CALLS) {
      return Promise.reject(notifyError("rate_limited"));
    }
    var id = requestId();
    message.id = id;
    notifyInFlight += 1;
    return new Promise(function (resolve, reject) {
      pendingNotify[id] = { resolve: resolve, reject: reject };
      post(message);
    });
  }

  function settleNotify(id, ok, value) {
    var entry = pendingNotify[id];
    if (!entry) return;
    delete pendingNotify[id];
    notifyInFlight -= 1;
    if (ok === true) {
      entry.resolve(value);
    } else {
      entry.reject(notifyError(value));
    }
  }

  function validNotifyId(id) {
    return typeof id === "string" && charCount(id) >= 1 && charCount(id) <= MAX_NOTIFY_ID_CHARS &&
      !hasForbiddenControl(id);
  }

  function scheduleNotification(options) {
    if (typeof options !== "object" || options === null) {
      return Promise.reject(new TypeError("webxdc.notifications.schedule needs an object"));
    }
    if (!validNotifyId(options.id)) return Promise.reject(notifyError("invalid_id"));
    var at = options.at;
    if (typeof at !== "number" || !isFinite(at) || Math.floor(at) !== at || at < 0) {
      return Promise.reject(notifyError("invalid_time"));
    }
    var now = Date.now();
    if (at <= now) return Promise.reject(notifyError("in_the_past"));
    if (at - now > MAX_NOTIFY_AHEAD_MS) return Promise.reject(notifyError("too_far_ahead"));
    if (typeof options.title !== "string" || options.title.trim() === "") {
      return Promise.reject(notifyError("invalid_title"));
    }
    if (charCount(options.title) > MAX_NOTIFY_TITLE_CHARS) {
      return Promise.reject(notifyError("title_too_long"));
    }
    var body = options.body === undefined ? "" : options.body;
    if (typeof body !== "string") return Promise.reject(new TypeError("webxdc.notifications body must be a string"));
    if (charCount(body) > MAX_NOTIFY_BODY_CHARS) return Promise.reject(notifyError("body_too_long"));
    return notifyCall({ type: "notify-schedule", nid: options.id, at: at, title: options.title, body: body })
      .then(function () {});
  }

  function cancelNotification(id) {
    if (!validNotifyId(id)) return Promise.reject(notifyError("invalid_id"));
    return notifyCall({ type: "notify-cancel", nid: id }).then(function (removed) {
      return removed === true;
    });
  }

  function listNotifications() {
    return notifyCall({ type: "notify-list" }).then(function (listed) {
      if (!Array.isArray(listed)) return [];
      return listed.map(function (entry) {
        return Object.freeze({ id: entry.id, at: entry.at, title: entry.title, body: entry.body });
      });
    });
  }

  // The Yappers theme (`theme.rs`): every Yapp unless its manifest says `[yappers] theme = "none"`.
  // The host's look goes on the root as --yp-* properties (the host stylesheets `yappers-base.css` and `yappers-theme.css` read
  // them), and again on every look change, then `onThemeChange` listeners hear it.
  var themed = typeof initial.theme === "object" && initial.theme !== null;
  var theme = null;
  var themeListeners = [];

  function applyTheme(next) {
    if (typeof next !== "object" || next === null || typeof next.vars !== "object") return;
    var root = document.documentElement;
    if (!root) return;
    for (var name in next.vars) {
      if (Object.prototype.hasOwnProperty.call(next.vars, name)) {
        root.style.setProperty("--yp-" + name, String(next.vars[name]));
      }
    }
    root.setAttribute("data-yp-look", String(next.look));
    root.setAttribute("data-yp-scheme", String(next.scheme));
    root.style.colorScheme = next.scheme === "light" ? "light" : "dark";
    theme = Object.freeze({ look: String(next.look), scheme: String(next.scheme) });
  }

  function receiveTheme(next) {
    applyTheme(next);
    for (var index = 0; index < themeListeners.length; index += 1) {
      try {
        themeListeners[index](theme);
      } catch (_) {}
    }
  }

  function onThemeChange(listener) {
    if (typeof listener !== "function") {
      throw new TypeError("webxdc.yappers.onThemeChange needs a function");
    }
    if (!themed) return function () {};
    themeListeners.push(listener);
    return function () {
      var at = themeListeners.indexOf(listener);
      if (at >= 0) themeListeners.splice(at, 1);
    };
  }

  if (themed) applyTheme(initial.theme);

  var api = {
    selfAddr: initial.selfAddr,
    selfName: initial.selfName,
    sendUpdate: sendUpdate,
    setUpdateListener: setUpdateListener,
    sendUpdateInterval: 1000,
    sendUpdateMaxSize: 16000,
    joinRealtimeChannel: joinRealtimeChannel,
    sendToChat: sendToChat,
    importFiles: importFiles,
    host: Object.freeze({ call: hostCall })
  };
  if (typeof initial.notifications === "string") {
    var notificationsPermission = initial.notifications;
    api.notifications = Object.freeze({
      get permission() {
        return notificationsPermission;
      },
      schedule: scheduleNotification,
      cancel: cancelNotification,
      list: listNotifications
    });
  }
  // The host's share of this device in the instance: "open", "nearly_full" (three quarters in
  // use; every update still saves) or "full" (only a checkpoint saves). A checkpoint releases
  // this device's earlier updates, so an app that checkpoints when it hears "nearly_full" never
  // fills. Other members write on their own shares.
  var STORAGE_STATES = ["open", "nearly_full", "full"];
  var storageState = "open";
  var storageListeners = [];

  function receiveStorageState(next) {
    if (STORAGE_STATES.indexOf(next) < 0 || next === storageState) return;
    storageState = next;
    for (var index = 0; index < storageListeners.length; index += 1) {
      try {
        storageListeners[index](storageState);
      } catch (_) {}
    }
  }

  function onStorageChange(listener) {
    if (typeof listener !== "function") {
      throw new TypeError("webxdc.yappers.onStorageChange needs a function");
    }
    storageListeners.push(listener);
    return function () {
      var at = storageListeners.indexOf(listener);
      if (at >= 0) storageListeners.splice(at, 1);
    };
  }

  // Only one source is active. Startup may precede the pane listener, so keep
  // the most recent load and bounded controls until the native host is ready.
  var videoId = 0, videoReady = false, videoQueue = [], videoListeners = new Set();
  function videoCommand(command) {
    var message = { type: "link-video", id: videoId, command: command };
    if (videoReady) post(message);
    else if (videoQueue.length < 16) videoQueue.push(message);
  }
  function videoEvent(event) {
    if (!initial.linkVideo || !event) return;
    if (event.type === "ready") {
      videoReady = true;
      videoQueue.splice(0).forEach(post);
    } else if (event.type === "state" && event.id === videoId) {
      Object.freeze(event);
      videoListeners.forEach(function (fn) { try { fn(event); } catch (_) {} });
    }
  }
  var exportState = null;
  var extensions = {
    api: initial.api,
    context: initial.context,
    canWrite: Boolean(initial.canWrite),
    deployer: initial.deployerAddr || null,
    // ADR 0069: who sent this Yapp, as the opening chat names them. A hosted Yapp shows it when
    // its host is away; plain text, never markup.
    deployerName: typeof initial.deployerName === "string" ? initial.deployerName : "",
    // ADR 0069: this exact device sent the Yapp, so this page is its one host.
    isHost: initial.isHost === true,
    // ADR 0069: the deployer's signed profile, as this host holds it, marks a bot account. A
    // referee-style Yapp treats the deployer's state as authoritative only when this is true.
    deployerIsBot: initial.deployerIsBot === true,
    get storageFull() {
      return storageState === "full";
    },
    get storage() {
      return storageState;
    },
    onStorageChange: onStorageChange,
    sendCheckpoint: sendCheckpoint,
    // Yapps compaction (`bridge_durability.rs`): the app assigns a function that returns its
    // whole shared state as JSON data. The extension stays frozen; this accessor is the one
    // thing an app may set on it. Only the host asks for the export (`__webxdcExportState`).
    get exportState() {
      return exportState;
    },
    set exportState(value) {
      exportState = typeof value === "function" ? value : null;
    },
    /** `{ look, scheme }` of the Yappers theme, or null for a Yapp whose manifest says `theme = "none"`. */
    get theme() {
      return theme;
    },
    onThemeChange: onThemeChange
  };
  if (initial.linkVideo === true) {
    extensions.linkVideo = Object.freeze({
      load: function (url) {
        if (typeof url !== "string" || !url || byteLength(url) > 2048) throw new TypeError("invalid_video_url");
        videoId = (videoId + 1) >>> 0;
        videoQueue = [];
        videoCommand({ action: "load", url: url });
        return videoId;
      },
      play: function () { videoCommand({ action: "play" }); },
      pause: function () { videoCommand({ action: "pause" }); },
      seek: function (position) {
        if (!Number.isFinite(position) || position < 0 || position > 604800) throw new RangeError("invalid_position");
        videoCommand({ action: "seek", position: position });
      },
      setRate: function (rate) {
        if (!Number.isFinite(rate) || rate < 0.25 || rate > 4) throw new RangeError("invalid_rate");
        videoCommand({ action: "rate", rate: rate });
      },
      close: function () {
        videoQueue = [];
        if (videoReady) videoCommand({ action: "close" });
        videoId = (videoId + 1) >>> 0;
      },
      onState: function (fn) {
        if (typeof fn !== "function") throw new TypeError("invalid_listener");
        videoListeners.add(fn);
        return function () { videoListeners.delete(fn); };
      }
    });
  }
  api.yappers = Object.freeze(extensions);

  // The host's Compact press: post the app's export as `export-state` pieces of at most
  // `pieceChars` characters, or one `missing` piece when there is none or it throws.
  function postExportState(pieceChars) {
    var text;
    try {
      text = exportState ? JSON.stringify(exportState()) : undefined;
    } catch (_) {
      text = undefined;
    }
    if (typeof text !== "string") {
      post({ type: "export-state", seq: 0, last: true, data: "", missing: true });
      return;
    }
    var count = Math.max(1, Math.ceil(text.length / pieceChars));
    for (var index = 0; index < count; index++) {
      post({
        type: "export-state",
        seq: index,
        last: index === count - 1,
        data: text.slice(index * pieceChars, (index + 1) * pieceChars)
      });
    }
  }

  try {
    Object.defineProperty(window, "__webxdcStorageState", {
      configurable: false,
      enumerable: false,
      value: receiveStorageState
    });
  } catch (_) {
    window.__webxdcStorageState = receiveStorageState;
  }

  try {
    Object.defineProperty(window, "webxdc", {
      configurable: false,
      enumerable: true,
      writable: false,
      value: Object.freeze(api)
    });
  } catch (_) {
    window.webxdc = Object.freeze(api);
  }

  try {
    Object.defineProperty(window, "__webxdcRealtimeJoined", {
      configurable: false,
      enumerable: false,
      value: realtimeJoined
    });
  } catch (_) {
    window.__webxdcRealtimeJoined = realtimeJoined;
  }

  try {
    Object.defineProperty(window, "__webxdcReceiveRealtime", {
      configurable: false,
      enumerable: false,
      value: receiveRealtime
    });
  } catch (_) {
    window.__webxdcReceiveRealtime = receiveRealtime;
  }

  try {
    Object.defineProperty(window, "__webxdcReceiveUpdate", {
      configurable: false,
      enumerable: false,
      value: receiveUpdate
    });
  } catch (_) {
    window.__webxdcReceiveUpdate = receiveUpdate;
  }

  try {
    Object.defineProperty(window, "__webxdcSendToChatResult", {
      configurable: false,
      enumerable: false,
      value: settleChat
    });
  } catch (_) {
    window.__webxdcSendToChatResult = settleChat;
  }

  // The host's watchdog: a beat a second while this page's main thread is free. A page stuck in
  // a loop, or whose renderer is gone, stops beating, and the host closes it and tells the person.
  // The timer is taken now, before the app's own code runs, so the app cannot replace it.
  var beat = window.setInterval;
  if (typeof beat === "function") {
    post({ type: "heartbeat" });
    beat.call(window, function () {
      post({ type: "heartbeat" });
    }, HEARTBEAT_MS);
  }

  var importHooks = {
    __webxdcHostCallResult: settleHostCall,
    __webxdcNotificationsResult: settleNotify,
    __webxdcImportFilesResult: settleImportFiles,
    __webxdcImportBegin: beginImport,
    __webxdcImportChunk: importChunk,
    __webxdcImportEnd: endImport,
    __webxdcExportState: postExportState,
    __webxdcReclaimSnapshot: reclaimSnapshot,
    __webxdcReclaimLock: reclaimLockAt,
    __webxdcReclaimCancel: reclaimCancel
  };
  // Every Yapp gets the hook, locked before its own code runs, so a Yapp that opted out of the
  // theme cannot plant its own and read the host's look: for it the hook does nothing.
  importHooks.__webxdcVideo = videoEvent;
  importHooks.__webxdcTheme = themed ? receiveTheme : function () {};
  Object.keys(importHooks).forEach(function (name) {
    try {
      Object.defineProperty(window, name, {
        configurable: false,
        enumerable: false,
        value: importHooks[name]
      });
    } catch (_) {
      window[name] = importHooks[name];
    }
  });
  if (initial.linkVideo === true) post({ type: "link-video", id: 0, command: { action: "connect" } });
})();
