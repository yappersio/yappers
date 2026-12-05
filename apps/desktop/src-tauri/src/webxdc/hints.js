// Resource hints a mini app script may not add (the served page is rewritten
// by webxdc/hints.rs). Runs in every frame before any app script. A link whose
// `rel` names a hint can make the engine connect past the proxy, so:
//   - every DOM path that sets a `rel` value drops the hint tokens;
//   - markup a script hands to a live parser gets the same shape-preserving
//     rewrite as a served page (document.write refuses a tag split over calls);
//   - documents parsed off-screen (DOMParser, XHR, XSLT) are scrubbed before
//     the script can move their nodes in.
// The intrinsics are captured first and only array literals are built, so an
// app that later patches a prototype cannot change how a check behaves.
(function () {
  'use strict';
  if (window.__webxdcHints === true) return;
  Object.defineProperty(window, '__webxdcHints', { value: true });
  var HINTS = ['preconnect', 'dns-prefetch', 'prefetch', 'preload', 'modulepreload', 'prerender'];
  var MARK = '__webxdcRelList';
  var WORK_PER_UNIT = 8;
  var WORK_FLOOR = 1048576;
  var apply = Reflect.apply;
  var describe = Object.getOwnPropertyDescriptor;
  var define = Object.defineProperty;
  var Text = String;
  var Bytes = Uint8Array;
  var Refused = TypeError;
  var charCodeAt = String.prototype.charCodeAt;
  var indexOf = String.prototype.indexOf;
  var lastIndexOf = String.prototype.lastIndexOf;
  var slice = String.prototype.slice;

  function code(text, at) { return apply(charCodeAt, text, [at]); }
  function isSpace(c) { return c === 9 || c === 10 || c === 12 || c === 13 || c === 32; }
  function lower(c) { return c >= 65 && c <= 90 ? c + 32 : c; }

  function sameAscii(text, start, end, word) {
    if (end - start !== word.length) return false;
    for (var index = 0; index < word.length; index += 1) {
      if (lower(code(text, start + index)) !== code(word, index)) return false;
    }
    return true;
  }

  function isHint(text, start, end) {
    for (var index = 0; index < HINTS.length; index += 1) {
      if (sameAscii(text, start, end, HINTS[index])) return true;
    }
    return false;
  }

  // A `rel` value with its hint tokens dropped; a DOM API stores it as given.
  function cleanTokens(value) {
    if (value === null || value === undefined) return value;
    var text = Text(value);
    var kept = '';
    var dropped = false;
    var at = 0;
    while (at < text.length) {
      while (at < text.length && isSpace(code(text, at))) at += 1;
      var start = at;
      while (at < text.length && !isSpace(code(text, at))) at += 1;
      if (start === at) continue;
      if (isHint(text, start, at)) dropped = true;
      else kept = kept === '' ? apply(slice, text, [start, at]) : kept + ' ' + apply(slice, text, [start, at]);
    }
    return dropped ? kept : text;
  }

  // The rewrite of webxdc/hints.rs: every `<link` is read as a start tag and
  // the hint tokens of each `rel` value become `x` letters; a token holding
  // `&` loses its `&`. `open` is true when a candidate tag is not closed.
  function rewriteMarkup(value) {
    var text = Text(value);
    var end = text.length;
    var scan = { budget: end * WORK_PER_UNIT + WORK_FLOOR, mask: null, open: false };
    var at = 0;
    for (;;) {
      var lt = apply(indexOf, text, ['<', at]);
      if (lt < 0) break;
      at = lt + 1;
      if (lt + 5 < end && sameAscii(text, lt + 1, lt + 5, 'link')) {
        var next = code(text, lt + 5);
        if ((isSpace(next) || next === 47 || next === 62) && !scanTag(text, lt + 5, scan)) {
          throw new Refused('webxdc: this markup is too malformed to check for resource hints');
        }
      }
    }
    var tail = apply(lastIndexOf, text, ['<']);
    if (tail >= 0 && end - tail <= 5 && sameAscii(text, tail + 1, end, apply(slice, 'link', [0, end - tail - 1]))) {
      scan.open = true;
    }
    return { text: scan.mask === null ? text : masked(text, scan.mask), open: scan.open };
  }

  function spend(scan, work) {
    scan.budget -= work;
    return scan.budget >= 0;
  }

  function scanTag(text, at, scan) {
    var end = text.length;
    for (;;) {
      var from = at;
      while (at < end && (isSpace(code(text, at)) || code(text, at) === 47)) at += 1;
      if (!spend(scan, at - from + 1)) return false;
      if (at >= end) { scan.open = true; return true; }
      if (code(text, at) === 62) return true;
      var nameStart = at;
      at += 1;
      while (at < end) {
        var c = code(text, at);
        if (isSpace(c) || c === 47 || c === 62 || c === 61) break;
        at += 1;
      }
      var isRel = sameAscii(text, nameStart, at, 'rel');
      while (at < end && isSpace(code(text, at))) at += 1;
      if (!spend(scan, at - nameStart)) return false;
      if (at >= end) { scan.open = true; return true; }
      if (code(text, at) !== 61) continue;
      at += 1;
      var gap = at;
      while (at < end && isSpace(code(text, at))) at += 1;
      if (at >= end) { scan.open = true; return true; }
      var first = code(text, at);
      if (first === 62) return true;
      var valueStart;
      var valueEnd;
      var after;
      if (first === 34 || first === 39) {
        valueStart = at + 1;
        var close = apply(indexOf, text, [first === 34 ? '"' : "'", valueStart]);
        valueEnd = close < 0 ? end : close;
        after = valueEnd + 1;
      } else {
        valueStart = at;
        while (at < end && !isSpace(code(text, at)) && code(text, at) !== 62) at += 1;
        valueEnd = at;
        after = at;
      }
      if (!spend(scan, valueEnd - gap + 1)) return false;
      if (isRel) markValue(text, valueStart, valueEnd, scan);
      if (after >= end) { scan.open = true; return true; }
      at = after;
    }
  }

  function markValue(text, start, end, scan) {
    var at = start;
    while (at < end) {
      while (at < end && isSpace(code(text, at))) at += 1;
      var tokenStart = at;
      var ampersand = false;
      while (at < end && !isSpace(code(text, at))) {
        if (code(text, at) === 38) ampersand = true;
        at += 1;
      }
      if (tokenStart === at || !(ampersand || isHint(text, tokenStart, at))) continue;
      if (scan.mask === null) scan.mask = new Bytes(text.length);
      var hint = !ampersand;
      for (var index = tokenStart; index < at; index += 1) {
        if (hint || code(text, index) === 38) scan.mask[index] = 1;
      }
    }
  }

  function masked(text, mask) {
    var out = '';
    var from = 0;
    for (var index = 0; index < text.length; index += 1) {
      if (mask[index] === 1) {
        out += apply(slice, text, [from, index]) + 'x';
        from = index + 1;
      }
    }
    return out + apply(slice, text, [from, text.length]);
  }

  function cleanMarkup(value) {
    if (value === null || value === undefined) return value;
    return rewriteMarkup(value).text;
  }

  // The value an attribute may hold: `rel` loses hint tokens and `srcdoc`
  // gets the markup rewrite, whatever element or namespace it is set on.
  function attributeValue(name, value) {
    var start = apply(lastIndexOf, name, [':']) + 1;
    if (sameAscii(name, start, name.length, 'rel')) return cleanTokens(value);
    if (sameAscii(name, start, name.length, 'srcdoc')) return cleanMarkup(value);
    return value;
  }

  function getter(proto, name) {
    var found = proto ? describe(proto, name) : undefined;
    return found && found.get ? found.get : null;
  }

  function wrapMethod(proto, name, make) {
    var found = proto ? describe(proto, name) : undefined;
    if (!found || typeof found.value !== 'function') return;
    define(proto, name, {
      configurable: true,
      enumerable: found.enumerable,
      writable: true,
      value: make(found.value)
    });
  }

  function wrapSetter(proto, name, transform) {
    var found = proto ? describe(proto, name) : undefined;
    if (!found || typeof found.set !== 'function') return;
    var set = found.set;
    define(proto, name, {
      configurable: true,
      enumerable: found.enumerable,
      get: found.get,
      set: function (value) { apply(set, this, [transform(this, value)]); }
    });
  }

  function proto(name) {
    var holder = window[name];
    return typeof holder === 'function' ? holder.prototype : null;
  }

  var ElementProto = proto('Element');
  var AttrProto = proto('Attr');
  var attrName = getter(AttrProto, 'name');
  var attrValue = AttrProto ? describe(AttrProto, 'value') : undefined;
  var nodeType = getter(proto('Node'), 'nodeType');
  var localName = getter(ElementProto, 'localName');
  var getAttribute = ElementProto ? ElementProto.getAttribute : null;
  var setAttribute = ElementProto ? ElementProto.setAttribute : null;
  var templateContent = getter(proto('HTMLTemplateElement'), 'content');
  var nodeListLength = getter(proto('NodeList'), 'length');
  var nodeListItem = proto('NodeList') ? proto('NodeList').item : null;
  var selectInElement = ElementProto ? ElementProto.querySelectorAll : null;
  var selectInDocument = proto('Document') ? proto('Document').querySelectorAll : null;
  var selectInFragment = proto('DocumentFragment') ? proto('DocumentFragment').querySelectorAll : null;

  function attrHint(attr) {
    try {
      var name = apply(attrName, attr, []);
      var value = apply(attrValue.get, attr, []);
      var clean = attributeValue(name, value);
      if (clean !== value) apply(attrValue.set, attr, [clean]);
    } catch (_) {}
  }

  // Clean every link `rel` in a node parsed off-screen, template contents too.
  function scrub(root) {
    try {
      var type = apply(nodeType, root, []);
      var select = type === 1 ? selectInElement : type === 9 ? selectInDocument : type === 11 ? selectInFragment : null;
      if (!select) return root;
      var found = apply(select, root, ['link, template']);
      var count = apply(nodeListLength, found, []);
      for (var index = 0; index < count; index += 1) {
        var element = apply(nodeListItem, found, [index]);
        if (apply(localName, element, []) === 'template') {
          scrub(apply(templateContent, element, []));
          continue;
        }
        var rel = apply(getAttribute, element, ['rel']);
        var clean = cleanTokens(rel);
        if (clean !== rel) apply(setAttribute, element, ['rel', clean]);
      }
    } catch (_) {}
    return root;
  }

  // Attributes, by name or as nodes.
  wrapMethod(ElementProto, 'setAttribute', function (original) {
    return function (name, value) {
      if (arguments.length < 2) return apply(original, this, arguments);
      var key = Text(name);
      return apply(original, this, [key, attributeValue(key, value)]);
    };
  });
  wrapMethod(ElementProto, 'setAttributeNS', function (original) {
    return function (namespace, name, value) {
      if (arguments.length < 3) return apply(original, this, arguments);
      var key = Text(name);
      return apply(original, this, [namespace, key, attributeValue(key, value)]);
    };
  });
  function cleanAttrFirst(original) {
    return function (attr) {
      attrHint(attr);
      return apply(original, this, arguments);
    };
  }
  wrapMethod(ElementProto, 'setAttributeNode', cleanAttrFirst);
  wrapMethod(ElementProto, 'setAttributeNodeNS', cleanAttrFirst);
  wrapMethod(proto('NamedNodeMap'), 'setNamedItem', cleanAttrFirst);
  wrapMethod(proto('NamedNodeMap'), 'setNamedItemNS', cleanAttrFirst);
  wrapSetter(AttrProto, 'value', function (attr, value) {
    return attributeValue(apply(attrName, attr, []), value);
  });
  function attrNodeValue(node, value) {
    return apply(nodeType, node, []) === 2 ? attributeValue(apply(attrName, node, []), value) : value;
  }
  wrapSetter(proto('Node'), 'nodeValue', attrNodeValue);
  wrapSetter(proto('Node'), 'textContent', attrNodeValue);

  // The link's own reflections; its token list is marked so the list
  // methods below know it is a `rel` list.
  var LinkProto = proto('HTMLLinkElement');
  wrapSetter(LinkProto, 'rel', function (_, value) { return cleanTokens(value); });
  wrapSetter(LinkProto, 'relList', function (_, value) { return cleanTokens(value); });
  var relList = LinkProto ? describe(LinkProto, 'relList') : undefined;
  if (relList && relList.get) {
    var readRelList = relList.get;
    define(LinkProto, 'relList', {
      configurable: true,
      enumerable: relList.enumerable,
      set: describe(LinkProto, 'relList').set,
      get: function () {
        var list = apply(readRelList, this, []);
        if (list && list[MARK] !== true) define(list, MARK, { value: true });
        return list;
      }
    });
  }
  var TokenListProto = proto('DOMTokenList');
  wrapMethod(TokenListProto, 'add', function (original) {
    return function () {
      if (this[MARK] !== true) return apply(original, this, arguments);
      for (var index = 0; index < arguments.length; index += 1) {
        var token = Text(arguments[index]);
        if (!isHint(token, 0, token.length)) apply(original, this, [token]);
      }
    };
  });
  wrapMethod(TokenListProto, 'toggle', function (original) {
    return function (token) {
      if (this[MARK] === true) {
        var text = Text(token);
        if (isHint(text, 0, text.length)) return false;
      }
      return apply(original, this, arguments);
    };
  });
  wrapMethod(TokenListProto, 'replace', function (original) {
    return function (token, replacement) {
      if (this[MARK] === true) {
        var text = Text(replacement);
        if (isHint(text, 0, text.length)) return false;
      }
      return apply(original, this, arguments);
    };
  });
  wrapSetter(TokenListProto, 'value', function (list, value) {
    return list[MARK] === true ? cleanTokens(value) : value;
  });

  // Markup parsed straight into a live tree.
  function markupSetter(_, value) { return cleanMarkup(value); }
  wrapSetter(ElementProto, 'innerHTML', markupSetter);
  wrapSetter(ElementProto, 'outerHTML', markupSetter);
  wrapSetter(proto('ShadowRoot'), 'innerHTML', markupSetter);
  wrapSetter(proto('HTMLIFrameElement'), 'srcdoc', markupSetter);
  function markupArgument(position) {
    return function (original) {
      return function () {
        if (arguments.length <= position) return apply(original, this, arguments);
        var first = arguments[0];
        var second = arguments[1];
        var clean = cleanMarkup(arguments[position]);
        if (position === 0) {
          return arguments.length > 1 ? apply(original, this, [clean, second]) : apply(original, this, [clean]);
        }
        return apply(original, this, [first, clean]);
      };
    };
  }
  wrapMethod(ElementProto, 'insertAdjacentHTML', markupArgument(1));
  wrapMethod(ElementProto, 'setHTMLUnsafe', markupArgument(0));
  wrapMethod(ElementProto, 'setHTML', markupArgument(0));
  wrapMethod(proto('ShadowRoot'), 'setHTMLUnsafe', markupArgument(0));
  wrapMethod(proto('ShadowRoot'), 'setHTML', markupArgument(0));
  wrapMethod(proto('Range'), 'createContextualFragment', markupArgument(0));
  function writer(original) {
    return function () {
      var markup = '';
      for (var index = 0; index < arguments.length; index += 1) markup += Text(arguments[index]);
      var rewritten = rewriteMarkup(markup);
      if (rewritten.open) {
        throw new Refused('webxdc: document.write may not end inside a <link> tag');
      }
      return apply(original, this, [rewritten.text]);
    };
  }
  function inserter(original) {
    return function (command, showUi, value) {
      var name = Text(command);
      // The engine's print command opens its print UI over the host, as window.print would.
      if (sameAscii(name, 0, name.length, 'print')) return false;
      if (arguments.length > 2 && sameAscii(name, 0, name.length, 'inserthtml')) {
        return apply(original, this, [name, showUi, cleanMarkup(value)]);
      }
      return apply(original, this, arguments);
    };
  }
  var documents = [proto('Document'), proto('HTMLDocument')];
  for (var holder = 0; holder < documents.length; holder += 1) {
    wrapMethod(documents[holder], 'write', writer);
    wrapMethod(documents[holder], 'writeln', writer);
    wrapMethod(documents[holder], 'execCommand', inserter);
  }

  // Documents and fragments parsed off-screen.
  function scrubResult(original) {
    return function () { return scrub(apply(original, this, arguments)); };
  }
  wrapMethod(proto('DOMParser'), 'parseFromString', scrubResult);
  wrapMethod(proto('XSLTProcessor'), 'transformToDocument', scrubResult);
  wrapMethod(proto('XSLTProcessor'), 'transformToFragment', scrubResult);
  if (typeof Document === 'function') wrapMethod(Document, 'parseHTMLUnsafe', scrubResult);
  function scrubGetter(name) {
    var XhrProto = proto('XMLHttpRequest');
    var found = XhrProto ? describe(XhrProto, name) : undefined;
    if (!found || !found.get) return;
    var read = found.get;
    define(XhrProto, name, {
      configurable: true,
      enumerable: found.enumerable,
      get: function () {
        var value = apply(read, this, []);
        return value !== null && typeof value === 'object' ? scrub(value) : value;
      }
    });
  }
  scrubGetter('responseXML');
  scrubGetter('response');
})();
