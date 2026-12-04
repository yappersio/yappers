// The mobile views' frame guard (webxdc/runner/native_view.rs). Android's
// document-start script does not reach a frame's initial empty document (a
// src-less or about:blank iframe has no navigation for the engine to inject
// into), and an app reaches that realm in the same task it inserts the frame.
// So the moment any DOM path connects a frame, the frame's realm runs the
// prelude and this guard before the inserting call returns; the parser's own
// frames are guarded by a mutation observer, whose callback runs before the
// parser's next script. The intrinsics are captured first, so an app that
// later patches a prototype cannot change how the guard behaves.
//
// A src-less or about:blank frame fires `load` synchronously inside the
// inserting call, and a handler the app set (`onload`, or an inline
// attribute the parser reads) runs there, before the call returns (review
// YA-9). A capturing `load` listener on the document and on every shadow root,
// added before any app script, guards the frame first: capture listeners of
// the path run before the frame's own. Every wrapped call also guards the
// window's frame list whatever it was handed, so markup split across
// `document.write` arguments or calls cannot connect an unguarded frame.
function webxdcFrameGuard(prelude) {
  'use strict';
  if (window.__webxdcFrameGuard === true) return;
  Object.defineProperty(window, '__webxdcFrameGuard', { value: true });
  var apply = Reflect.apply;
  var describe = Object.getOwnPropertyDescriptor;
  var define = Object.defineProperty;
  var source = prelude + '\n(' + apply(Function.prototype.toString, webxdcFrameGuard, []) + ')(' +
    JSON.stringify(prelude) + ');';
  var NodeProto = Node.prototype;
  var ElementProto = Element.prototype;
  var localNameOf = describe(ElementProto, 'localName').get;
  var nodeTypeOf = describe(NodeProto, 'nodeType').get;
  var parentOf = describe(NodeProto, 'parentNode').get;
  var queryAll = ElementProto.querySelectorAll;
  var fragmentQueryAll = DocumentFragment.prototype.querySelectorAll;
  var documentQueryAll = Document.prototype.querySelectorAll;
  var iframeWindow = describe(HTMLIFrameElement.prototype, 'contentWindow').get;
  var shadowRootDescriptor = describe(ElementProto, 'shadowRoot');
  var openShadowOf = shadowRootDescriptor && shadowRootDescriptor.get;
  var attachShadow = ElementProto.attachShadow;
  // Closed shadow roots, which `shadowRoot` does not show: kept as the app attaches them.
  var closedRoots = typeof WeakMap === 'function' ? new WeakMap() : null;
  var rootOf = closedRoots && WeakMap.prototype.get;
  var keepRoot = closedRoots && WeakMap.prototype.set;
  var lengthDescriptor = describe(window, 'length');
  var windowLength = lengthDescriptor && lengthDescriptor.get;
  var indexOf = String.prototype.indexOf;
  var toLower = String.prototype.toLowerCase;
  var listen = NodeProto.addEventListener;
  var eventTargetDescriptor = typeof Event === 'function' ? describe(Event.prototype, 'target') : null;
  var eventTargetOf = eventTargetDescriptor && eventTargetDescriptor.get;
  var observer = null;

  // Run the prelude and this guard in a frame's realm, once. The realm is new
  // and still unreachable by app code, so its own eval is the original.
  function guardWindow(win) {
    try {
      if (win === null || win === undefined || win === window) return;
      if (win.__webxdcFrameGuard === true) return;
      win.eval(source);
    } catch (_) {
      // A cross-origin or closed frame: nothing of the app's realm lives there.
    }
  }

  function guardFrame(element) {
    var name = apply(localNameOf, element, []);
    if (name === 'iframe') guardWindow(apply(iframeWindow, element, []));
    else if (name === 'frame') guardWindow(element.contentWindow);
  }

  // Every child frame's realm of this window, wherever its element lives (a
  // shadow tree too): the engine's own list, which no app property hides.
  function guardChildWindows() {
    try {
      var count = windowLength ? apply(windowLength, window, []) : 0;
      for (var index = 0; index < count; index += 1) guardWindow(window[index]);
    } catch (_) {
      // No frame list in this realm: the element walk still guards.
    }
  }

  // A frame's `load`, in the capture phase: before any handler of the app's.
  function onLoad(event) {
    try {
      var target = eventTargetOf ? apply(eventTargetOf, event, []) : event.target;
      if (target && apply(nodeTypeOf, target, []) === 1) guardFrame(target);
    } catch (_) {
      // Not an element: the frame list below still guards.
    }
    guardChildWindows();
  }

  // `load` does not cross a shadow boundary, so each root listens too.
  function listenForLoads(root) {
    try {
      if (typeof listen === 'function') apply(listen, root, ['load', onLoad, true]);
    } catch (_) {
      // Not an event target: the wrapped DOM paths still guard.
    }
  }

  // The shadow root `element` hosts, open or closed, if any.
  function shadowOf(element) {
    var root = openShadowOf ? apply(openShadowOf, element, []) : null;
    if (!root && closedRoots) root = apply(rootOf, closedRoots, [element]);
    return root || null;
  }

  // Every frame element in `node` (an element, a fragment, a shadow root or a
  // document), `node` itself included, through every shadow tree within it.
  function collectFrames(node, frames) {
    var type = apply(nodeTypeOf, node, []);
    var all;
    if (type === 1) {
      if (/^i?frame$/.test(apply(localNameOf, node, []))) frames.push(node);
      var own = shadowOf(node);
      if (own) collectFrames(own, frames);
      all = apply(queryAll, node, ['*']);
    } else if (type === 9) {
      all = apply(documentQueryAll, node, ['*']);
    } else if (type === 11) {
      all = apply(fragmentQueryAll, node, ['*']);
    } else {
      return frames;
    }
    for (var index = 0; index < all.length; index += 1) {
      var element = all[index];
      if (/^i?frame$/.test(apply(localNameOf, element, []))) frames.push(element);
      var root = shadowOf(element);
      if (root) collectFrames(root, frames);
    }
    return frames;
  }

  function guardTree(node) {
    try {
      var frames = collectFrames(node, []);
      for (var index = 0; index < frames.length; index += 1) guardFrame(frames[index]);
    } catch (_) {
      // Not a node: nothing to guard.
    }
    guardChildWindows();
  }

  // Frames among the nodes a call is handed; collected before the call, since
  // a fragment is empty once its children moved.
  function framesIn(values) {
    var frames = [];
    for (var index = 0; index < values.length; index += 1) {
      try {
        collectFrames(values[index], frames);
      } catch (_) {
        // A string or other value: no frame in it.
      }
    }
    return frames;
  }

  function wrapNodes(proto, name) {
    var original = proto && proto[name];
    if (typeof original !== 'function') return;
    define(proto, name, {
      configurable: true,
      writable: true,
      value: function () {
        var frames = framesIn(arguments);
        var result = apply(original, this, arguments);
        for (var index = 0; index < frames.length; index += 1) guardFrame(frames[index]);
        guardChildWindows();
        return result;
      },
    });
  }

  function mentionsFrame(markup) {
    try {
      return apply(indexOf, apply(toLower, String(markup), []), ['frame']) !== -1;
    } catch (_) {
      return true;
    }
  }

  // Whether any markup argument from `markupAt` on names a frame (`write`
  // takes many, and their pieces only make a tag together).
  function markupMentionsFrame(values, markupAt) {
    var joined = '';
    try {
      for (var index = markupAt; index < values.length; index += 1) joined += String(values[index]);
    } catch (_) {
      return true;
    }
    return mentionsFrame(joined);
  }

  // A markup call that may have made frames: guard the tree it wrote into,
  // and the window's frame list always (a tag split across calls).
  function wrapMarkup(proto, name, markupAt, scope) {
    var original = proto && proto[name];
    if (typeof original !== 'function') return;
    define(proto, name, {
      configurable: true,
      writable: true,
      value: function () {
        var result = apply(original, this, arguments);
        if (markupMentionsFrame(arguments, markupAt)) guardTree(scope(this));
        else guardChildWindows();
        return result;
      },
    });
  }

  function wrapMarkupSetter(proto, name, scope) {
    var descriptor = proto && describe(proto, name);
    if (!descriptor || typeof descriptor.set !== 'function') return;
    var set = descriptor.set;
    define(proto, name, {
      configurable: true,
      enumerable: descriptor.enumerable,
      get: descriptor.get,
      set: function (value) {
        var target = scope(this);
        apply(set, this, [value]);
        if (mentionsFrame(value)) guardTree(target);
      },
    });
  }

  function self(node) { return node; }
  function parentOrDocument(node) { return apply(parentOf, node, []) || document; }
  function wholeDocument() { return document; }

  // A shadow root the app attaches: kept when closed, so the walk reaches it,
  // and observed, as the parser may fill it.
  if (typeof attachShadow === 'function') {
    define(ElementProto, 'attachShadow', {
      configurable: true,
      writable: true,
      value: function () {
        var root = apply(attachShadow, this, arguments);
        if (closedRoots) apply(keepRoot, closedRoots, [this, root]);
        listenForLoads(root);
        observe(root);
        return root;
      },
    });
  }

  ['appendChild', 'insertBefore', 'replaceChild'].forEach(function (name) { wrapNodes(NodeProto, name); });
  ['append', 'prepend', 'replaceChildren', 'moveBefore'].forEach(function (name) {
    wrapNodes(ElementProto, name);
    wrapNodes(Document.prototype, name);
    wrapNodes(DocumentFragment.prototype, name);
  });
  ['before', 'after', 'replaceWith'].forEach(function (name) {
    wrapNodes(ElementProto, name);
    wrapNodes(CharacterData.prototype, name);
  });
  wrapNodes(ElementProto, 'insertAdjacentElement');
  if (typeof Range === 'function') {
    wrapNodes(Range.prototype, 'insertNode');
    wrapNodes(Range.prototype, 'surroundContents');
  }
  wrapMarkupSetter(ElementProto, 'innerHTML', self);
  wrapMarkupSetter(ElementProto, 'outerHTML', parentOrDocument);
  if (typeof ShadowRoot === 'function') {
    wrapMarkupSetter(ShadowRoot.prototype, 'innerHTML', self);
    wrapMarkup(ShadowRoot.prototype, 'setHTMLUnsafe', 0, self);
    wrapMarkup(ShadowRoot.prototype, 'setHTML', 0, self);
  }
  wrapMarkup(ElementProto, 'insertAdjacentHTML', 1, parentOrDocument);
  wrapMarkup(ElementProto, 'setHTMLUnsafe', 0, self);
  wrapMarkup(ElementProto, 'setHTML', 0, self);
  wrapMarkup(Document.prototype, 'write', 0, wholeDocument);
  wrapMarkup(Document.prototype, 'writeln', 0, wholeDocument);
  // An editing command inserts markup synchronously, as `insertHTML` does.
  wrapMarkup(Document.prototype, 'execCommand', 2, wholeDocument);

  // Frames the parser inserts: the observer's callback runs at the microtask
  // checkpoint before the parser runs its next script. Shadow roots the app
  // attaches are observed too.
  function observe(root) {
    try {
      if (observer) observer.observe(root, { childList: true, subtree: true });
    } catch (_) {
      // Not observable: the wrapped DOM paths still guard.
    }
  }
  listenForLoads(document);
  try {
    observer = new MutationObserver(function (records) {
      for (var index = 0; index < records.length; index += 1) {
        var added = records[index].addedNodes;
        for (var at = 0; at < added.length; at += 1) guardTree(added[at]);
      }
    });
    observe(document);
  } catch (_) {
    // No observer in this realm: the wrapped DOM paths still guard.
  }
}
