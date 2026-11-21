// The mobile views' frame guard (webxdc/runner/native_view.rs). Android's
// document-start script does not reach a frame's initial empty document (a
// src-less or about:blank iframe has no navigation for the engine to inject
// into), and an app reaches that realm in the same task it inserts the frame.
// So the moment any DOM path connects a frame, the frame's realm runs the
// prelude and this guard before the inserting call returns; the parser's own
// frames are guarded by a mutation observer, whose callback runs before the
// parser's next script. The intrinsics are captured first, so an app that
// later patches a prototype cannot change how the guard behaves.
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
  var indexOf = String.prototype.indexOf;
  var toLower = String.prototype.toLowerCase;
  var FRAMES = 'iframe,frame';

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

  // Every frame in `node` (an element, a fragment or a document) and `node` itself.
  function guardTree(node) {
    try {
      var type = apply(nodeTypeOf, node, []);
      var found;
      if (type === 1) {
        guardFrame(node);
        found = apply(queryAll, node, [FRAMES]);
      } else if (type === 9) {
        found = apply(documentQueryAll, node, [FRAMES]);
      } else if (type === 11) {
        found = apply(fragmentQueryAll, node, [FRAMES]);
      } else {
        return;
      }
      for (var index = 0; index < found.length; index += 1) guardFrame(found[index]);
    } catch (_) {
      // Not a node: nothing to guard.
    }
  }

  // Frames among the nodes a call is handed; collected before the call, since
  // a fragment is empty once its children moved.
  function framesIn(values) {
    var frames = [];
    for (var index = 0; index < values.length; index += 1) {
      var value = values[index];
      try {
        var type = apply(nodeTypeOf, value, []);
        if (type === 1 && /^i?frame$/.test(apply(localNameOf, value, []))) frames.push(value);
        var found = type === 1 ? apply(queryAll, value, [FRAMES])
          : type === 11 ? apply(fragmentQueryAll, value, [FRAMES]) : [];
        for (var at = 0; at < found.length; at += 1) frames.push(found[at]);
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

  // A markup call that may have made frames: guard the tree it wrote into.
  function wrapMarkup(proto, name, markupAt, scope) {
    var original = proto && proto[name];
    if (typeof original !== 'function') return;
    define(proto, name, {
      configurable: true,
      writable: true,
      value: function () {
        var result = apply(original, this, arguments);
        if (mentionsFrame(arguments[markupAt])) guardTree(scope(this));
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

  ['appendChild', 'insertBefore', 'replaceChild'].forEach(function (name) { wrapNodes(NodeProto, name); });
  ['append', 'prepend', 'replaceChildren'].forEach(function (name) {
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
  if (typeof ShadowRoot === 'function') wrapMarkupSetter(ShadowRoot.prototype, 'innerHTML', self);
  wrapMarkup(ElementProto, 'insertAdjacentHTML', 1, parentOrDocument);
  wrapMarkup(ElementProto, 'setHTMLUnsafe', 0, self);
  wrapMarkup(Document.prototype, 'write', 0, wholeDocument);
  wrapMarkup(Document.prototype, 'writeln', 0, wholeDocument);

  // Frames the parser inserts: the observer's callback runs at the microtask
  // checkpoint before the parser runs its next script.
  try {
    new MutationObserver(function (records) {
      for (var index = 0; index < records.length; index += 1) {
        var added = records[index].addedNodes;
        for (var at = 0; at < added.length; at += 1) guardTree(added[at]);
      }
    }).observe(document, { childList: true, subtree: true });
  } catch (_) {
    // No observer in this realm: the wrapped DOM paths still guard.
  }
}
