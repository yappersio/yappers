// Owned-page numeric/weak instrumentation. It never keeps DOM, media or callback owners alive.
export function installMemoryResourceCounters() {
  const urls = new Set(), rafs = new Set(), intervals = new Set(), idles = new Set();
  const bitmaps = [], audio = [], workers = [], canvases = [];
  const canvasKinds = new WeakMap();
  let madeUrls = 0, revokedUrls = 0, madeBitmaps = 0, closedBitmaps = 0;
  let pendingDecodes = 0, pendingBitmaps = 0;
  const createUrl = URL.createObjectURL, revokeUrl = URL.revokeObjectURL;
  URL.createObjectURL = function (...args) {
    const url = Reflect.apply(createUrl, this, args);
    madeUrls++; urls.add(url); return url;
  };
  URL.revokeObjectURL = function (url) {
    if (urls.delete(url)) revokedUrls++;
    return Reflect.apply(revokeUrl, this, [url]);
  };
  const request = window.requestAnimationFrame, cancel = window.cancelAnimationFrame;
  window.requestAnimationFrame = function (callback) {
    const id = request.call(this, time => { rafs.delete(id); callback(time); });
    rafs.add(id); return id;
  };
  window.cancelAnimationFrame = function (id) { rafs.delete(id); return cancel.call(this, id); };
  const requestIdle = window.requestIdleCallback, cancelIdle = window.cancelIdleCallback;
  window.requestIdleCallback = function (callback, options) {
    const id = requestIdle.call(this, deadline => { idles.delete(id); callback(deadline); }, options);
    idles.add(id); return id;
  };
  window.cancelIdleCallback = function (id) { idles.delete(id); return cancelIdle.call(this, id); };
  const decode = HTMLImageElement.prototype.decode;
  HTMLImageElement.prototype.decode = async function (...args) {
    pendingDecodes++;
    try { return await Reflect.apply(decode, this, args); }
    finally { pendingDecodes--; }
  };
  const repeat = window.setInterval, stop = window.clearInterval;
  window.setInterval = function (...args) {
    const id = Reflect.apply(repeat, this, args); intervals.add(id); return id;
  };
  window.clearInterval = function (id) { intervals.delete(id); return stop.call(this, id); };
  for (const name of ['AudioContext', 'webkitAudioContext', 'Worker', 'SharedWorker']) {
    const Native = window[name];
    if (typeof Native !== 'function') continue;
    window[name] = new Proxy(Native, { construct(target, args, newTarget) {
      const value = Reflect.construct(target, args, newTarget);
      const record = { ref: new WeakRef(value), kind: name, stopped: false };
      const collection = name.includes('AudioContext') ? audio : workers;
      collection.push(record);
      if (name === 'Worker') {
        const terminate = value.terminate;
        value.terminate = function (...values) {
          record.stopped = true; return Reflect.apply(terminate, this, values);
        };
      }
      return value;
    } });
  }
  const createBitmap = window.createImageBitmap;
  window.createImageBitmap = async function (...args) {
    pendingBitmaps++;
    let bitmap;
    try { bitmap = await Reflect.apply(createBitmap, this, args); }
    finally { pendingBitmaps--; }
    madeBitmaps++;
    const record = { ref: new WeakRef(bitmap), stopped: false };
    bitmaps.push(record);
    const close = bitmap.close;
    bitmap.close = function (...values) {
      if (!record.stopped) { record.stopped = true; closedBitmaps++; }
      return Reflect.apply(close, this, values);
    };
    return bitmap;
  };
  const getContext = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (kind, ...args) {
    const context = Reflect.apply(getContext, this, [kind, ...args]);
    if (context && !canvasKinds.has(this)) {
      canvasKinds.set(this, kind); canvases.push({ ref: new WeakRef(this), kind });
    }
    return context;
  };
  function live(records, classify) {
    const counts = {};
    for (let index = records.length - 1; index >= 0; index--) {
      const record = records[index], value = record.ref.deref();
      if (!value || record.stopped) { records.splice(index, 1); continue; }
      const key = classify(value, record);
      if (key === null) records.splice(index, 1);
      else counts[key] = (counts[key] ?? 0) + 1;
    }
    return counts;
  }
  window.__HUB_MEMORY_RESOURCES__ = { read: () => ({
    mockCallbacks: Object.keys(window.__TAURI_INTERNALS__?.callbacks ?? {}).length,
    pendingDrawWork: { imageDecodes: pendingDecodes, imageBitmaps: pendingBitmaps, idleCallbacks: idles.size },
    objectUrls: { created: madeUrls, revoked: revokedUrls, active: urls.size },
    imageBitmaps: { created: madeBitmaps, closed: closedBitmaps,
      reachableOpen: Object.values(live(bitmaps, value => value.width === 0 ? null : 'open'))
        .reduce((a, b) => a + b, 0) },
    audioContexts: live(audio, value => value.state === 'closed' ? null : value.state),
    workers: live(workers, (_, record) => record.kind),
    canvasContexts: live(canvases, (_, record) => record.kind),
    animationFrames: rafs.size, intervals: intervals.size,
  }) };
}
