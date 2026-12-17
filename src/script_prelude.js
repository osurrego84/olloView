// Entorno de los scripts de olloView: objeto `pm` compatible con el de Postman.
// Lo carga el motor (QuickJS) antes de cada script. Funciones nativas que pone Rust:
//   __native_send(json) -> json        petición HTTP (pm.sendRequest)
//   __native_hash(alg, hex, keyHex)    md5/sha1/sha256/sha384/sha512 y sus HMAC
//   __native_b64(hex, url), __native_unb64(b64), __native_utf8(str), __native_from_utf8(hex)
//   __native_uuid()

var __st = null;
var __results = { tests: [], console: [], errors: [], skipRequest: false, nextRequest: undefined };
var __timers = [];
var __timerSeq = 0;
var __clock = 0;
var __modules = {};
var __script = "";
var __lineOffset = 0;

function __str(v) {
  if (v === undefined) return "undefined";
  if (v === null) return "null";
  if (typeof v === "string") return v;
  if (v instanceof Error) return v.name + ": " + v.message;
  if (typeof v === "function") return "[function " + (v.name || "anónima") + "]";
  try {
    var s = JSON.stringify(v, function (k, x) { return x instanceof Url ? x.toString() : x; });
    return s === undefined ? String(v) : s;
  } catch (e) {
    return String(v);
  }
}

function __errMsg(e) {
  if (e === undefined || e === null) return String(e);
  if (!(e instanceof Error)) return __str(e);
  var msg = (e.name && e.name !== "Error" ? e.name + ": " : "") + e.message;
  var m = /:(\d+)(?::\d+)?\)?\s*$/m.exec(String(e.stack || ""));
  if (m && e.name !== "AssertionError") {
    var line = Number(m[1]) - __lineOffset;
    if (line > 0) msg += " (línea " + line + ")";
  }
  return msg;
}

globalThis.console = {};
["log", "info", "warn", "error", "debug"].forEach(function (level) {
  globalThis.console[level] = function () {
    var parts = [];
    for (var i = 0; i < arguments.length; i++) parts.push(__str(arguments[i]));
    __results.console.push({ level: level === "debug" ? "log" : level, text: parts.join(" "), source: __script });
  };
});

function __toVar(v) {
  if (v === undefined || v === null) return "";
  return typeof v === "object" ? JSON.stringify(v) : String(v);
}

function __hasOwn(o, k) {
  return Object.prototype.hasOwnProperty.call(o, k);
}

// ---------------------------------------------------------------------------
// Variables
// ---------------------------------------------------------------------------

function __dynamic(name) {
  switch (name) {
    case "$guid":
    case "$randomUUID":
      return __native_uuid();
    case "$timestamp":
      return String(Math.floor(Date.now() / 1000));
    case "$isoTimestamp":
      return new Date().toISOString();
    case "$randomInt":
      return String(Math.floor(Math.random() * 1001));
  }
  return undefined;
}

function __replaceIn(text, lookup) {
  if (typeof text !== "string") return text;
  for (var pass = 0; pass < 5; pass++) {
    var changed = false;
    text = text.replace(/\{\{\s*([^{}]+?)\s*\}\}/g, function (all, name) {
      var v = lookup(name);
      if (v === undefined) v = __dynamic(name);
      if (v === undefined) return all;
      changed = true;
      return __toVar(v);
    });
    if (!changed) break;
  }
  return text;
}

function VariableScope(map, opts) {
  this._m = map;
  this._opts = opts || {};
  if (this._opts.name !== undefined) this.name = this._opts.name;
}
VariableScope.prototype._writable = function (action) {
  if (this._opts.disabled) {
    console.warn("No hay un entorno activo: pm.environment." + action + "() no tiene efecto. Activa un entorno arriba a la derecha.");
    return false;
  }
  return true;
};
VariableScope.prototype.get = function (k) { return __hasOwn(this._m, k) ? this._m[k] : undefined; };
VariableScope.prototype.set = function (k, v) { if (this._writable("set")) this._m[String(k)] = __toVar(v); };
VariableScope.prototype.unset = function (k) { if (this._writable("unset")) delete this._m[k]; };
VariableScope.prototype.has = function (k) { return __hasOwn(this._m, k); };
VariableScope.prototype.clear = function () { if (this._writable("clear")) for (var k in this._m) delete this._m[k]; };
VariableScope.prototype.toObject = function () { return Object.assign({}, this._m); };
VariableScope.prototype.replaceIn = function (s) { return __replaceIn(s, function (n) { return pm.variables.get(n); }); };

// ---------------------------------------------------------------------------
// URL, listas de headers / query y bodies
// ---------------------------------------------------------------------------

function PropertyList(items) {
  this._items = (items || []).map(function (h) {
    return { key: String(h.key), value: h.value === undefined ? "" : String(h.value), disabled: !!h.disabled };
  });
}
PropertyList.prototype._norm = function (k) { return String(k).toLowerCase(); };
PropertyList.prototype._find = function (k) {
  var key = this._norm(k);
  return this._items.find(function (h) { return !h.disabled && h.key.toLowerCase() === key; });
};
PropertyList.prototype.get = function (k) { var h = this._find(k); return h ? h.value : undefined; };
PropertyList.prototype.one = function (k) { var h = this._find(k); return h ? { key: h.key, value: h.value } : undefined; };
PropertyList.prototype.has = function (k, v) { var h = this._find(k); return !!h && (v === undefined || h.value === String(v)); };
PropertyList.prototype._parse = function (h, v) {
  if (typeof h === "string" && v !== undefined) return { key: h, value: __toVar(v) };
  if (typeof h === "string") {
    var i = h.indexOf(":");
    return i < 0 ? { key: h.trim(), value: "" } : { key: h.slice(0, i).trim(), value: h.slice(i + 1).trim() };
  }
  return { key: String(h.key), value: __toVar(h.value), disabled: !!h.disabled };
};
PropertyList.prototype.add = function (h, v) { this._items.push(this._parse(h, v)); };
PropertyList.prototype.append = PropertyList.prototype.add;
PropertyList.prototype.upsert = function (h, v) {
  var item = this._parse(h, v);
  var found = this._find(item.key);
  if (found) found.value = item.value;
  else this._items.push(item);
};
PropertyList.prototype.remove = function (k) {
  var self = this;
  this._items = this._items.filter(function (h) {
    return typeof k === "function" ? !k(h) : h.key.toLowerCase() !== self._norm(k);
  });
};
PropertyList.prototype.clear = function () { this._items = []; };
PropertyList.prototype.toObject = function () {
  var o = {};
  this._items.forEach(function (h) { if (!h.disabled) o[h.key] = h.value; });
  return o;
};
PropertyList.prototype.all = function () { return this._items.filter(function (h) { return !h.disabled; }).map(function (h) { return { key: h.key, value: h.value }; }); };
PropertyList.prototype.each = function (fn) { this.all().forEach(fn); };
PropertyList.prototype.map = function (fn) { return this.all().map(fn); };
PropertyList.prototype.filter = function (fn) { return this.all().filter(fn); };
PropertyList.prototype.find = function (fn) { return this.all().find(fn); };
PropertyList.prototype.count = function () { return this.all().length; };
PropertyList.prototype.idx = function (i) { return this.all()[i]; };
PropertyList.prototype.toJSON = function () { return this._items; };
PropertyList.prototype.toString = function () {
  return this.all().map(function (h) { return h.key + ": " + h.value; }).join("\n");
};

function Url(raw) { this.update(raw); }
Url.prototype.update = function (raw) {
  var s = String(raw === undefined || raw === null ? "" : raw);
  var hash = "";
  var hi = s.indexOf("#");
  if (hi >= 0) { hash = s.slice(hi + 1); s = s.slice(0, hi); }
  var qs = "";
  var qi = s.indexOf("?");
  if (qi >= 0) { qs = s.slice(qi + 1); s = s.slice(0, qi); }
  var protocol = "";
  var pi = s.indexOf("://");
  if (pi >= 0) { protocol = s.slice(0, pi); s = s.slice(pi + 3); }
  var si = s.indexOf("/");
  var hostPort = si >= 0 ? s.slice(0, si) : s;
  this._path = si >= 0 ? s.slice(si) : "";
  var port = "";
  var m = /^(.*):(\d+)$/.exec(hostPort);
  if (m) { hostPort = m[1]; port = m[2]; }
  this.protocol = protocol;
  this._host = hostPort;
  this.port = port;
  this.hash = hash;
  this.query = new PropertyList(
    qs === "" ? [] : qs.split("&").map(function (pair) {
      var i = pair.indexOf("=");
      return i < 0 ? { key: pair, value: "" } : { key: pair.slice(0, i), value: pair.slice(i + 1) };
    })
  );
};
Object.defineProperty(Url.prototype, "host", { get: function () { return this._host.split("."); } });
Object.defineProperty(Url.prototype, "path", { get: function () { return this._path.split("/").filter(Boolean); } });
Url.prototype.getHost = function () { return this._host; };
Url.prototype.getPath = function () { return this._path || "/"; };
Url.prototype.getQueryString = function () {
  return this.query.all().map(function (q) { return q.value === "" ? q.key : q.key + "=" + q.value; }).join("&");
};
Url.prototype.getPathWithQuery = function () { var q = this.getQueryString(); return this.getPath() + (q ? "?" + q : ""); };
Url.prototype.getRemote = function () { return this._host + (this.port ? ":" + this.port : ""); };
Url.prototype.addQueryParams = function (params) { var self = this; (Array.isArray(params) ? params : [params]).forEach(function (p) { self.query.add(p); }); };
Url.prototype.removeQueryParams = function (keys) { var self = this; (Array.isArray(keys) ? keys : [keys]).forEach(function (k) { self.query.remove(typeof k === "string" ? k : k.key); }); };
Url.prototype.toString = function () {
  var out = (this.protocol ? this.protocol + "://" : "") + this._host + (this.port ? ":" + this.port : "") + this._path;
  var q = this.getQueryString();
  if (q) out += "?" + q;
  if (this.hash) out += "#" + this.hash;
  return out;
};
Url.prototype.toJSON = function () { return this.toString(); };

function RequestBody(b) {
  b = b || {};
  this.mode = b.mode || "raw";
  this.raw = b.raw || "";
  this.urlencoded = new PropertyList(b.urlencoded || []);
  this.formdata = new PropertyList(b.formdata || []);
}
RequestBody.prototype.update = function (x) {
  if (typeof x === "string") { this.mode = "raw"; this.raw = x; return; }
  if (!x) return;
  if (x.mode) this.mode = x.mode;
  if (x.raw !== undefined) this.raw = typeof x.raw === "string" ? x.raw : JSON.stringify(x.raw);
  if (x.urlencoded) this.urlencoded = new PropertyList(x.urlencoded);
};
RequestBody.prototype.toString = function () {
  if (this.mode === "urlencoded") return this.urlencoded.all().map(function (p) { return p.key + "=" + p.value; }).join("&");
  return this.raw;
};
RequestBody.prototype.isEmpty = function () { return this.toString() === ""; };
RequestBody.prototype.toJSON = function () {
  return { mode: this.mode, raw: this.raw, urlencoded: this.urlencoded._items };
};

function RequestObj(d) {
  d = d || {};
  this.id = d.id || "";
  this.name = d.name || "";
  this.method = (d.method || "GET").toUpperCase();
  this.url = new Url(d.url);
  this.headers = new PropertyList(d.headers);
  this.body = new RequestBody(d.body);
}
RequestObj.prototype.addHeader = function (h, v) { this.headers.add(h, v); };
RequestObj.prototype.upsertHeader = function (h, v) { this.headers.upsert(h, v); };
RequestObj.prototype.removeHeader = function (k) { this.headers.remove(typeof k === "string" ? k : k.key); };
RequestObj.prototype.addQueryParams = function (p) { this.url.addQueryParams(p); };
RequestObj.prototype.removeQueryParams = function (p) { this.url.removeQueryParams(p); };
RequestObj.prototype.toJSON = function () {
  return { method: String(this.method).toUpperCase(), url: this.url.toString(), headers: this.headers._items, body: this.body.toJSON() };
};

// ---------------------------------------------------------------------------
// Aserciones (subconjunto de Chai, como pm.expect de Postman)
// ---------------------------------------------------------------------------

function AssertionError(message) {
  this.name = "AssertionError";
  this.message = message;
  this.stack = "";
}
AssertionError.prototype = Object.create(Error.prototype);
AssertionError.prototype.constructor = AssertionError;

function __fmt(v) {
  if (typeof v === "string") return "'" + v + "'";
  if (v instanceof RegExp) return String(v);
  if (typeof v === "function") return "[Function]";
  if (Array.isArray(v) || (v && typeof v === "object")) {
    var s = __str(v);
    return s.length > 120 ? s.slice(0, 117) + "…" : s;
  }
  return String(v);
}

function __type(v) {
  if (v === null) return "null";
  if (Array.isArray(v)) return "array";
  if (v instanceof Date) return "date";
  if (v instanceof RegExp) return "regexp";
  return typeof v;
}

function __deepEq(a, b) {
  if (a === b) return true;
  if (typeof a === "number" && typeof b === "number" && isNaN(a) && isNaN(b)) return true;
  if (__type(a) !== __type(b)) return false;
  if (a instanceof Date) return a.getTime() === b.getTime();
  if (Array.isArray(a)) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) if (!__deepEq(a[i], b[i])) return false;
    return true;
  }
  if (a && typeof a === "object") {
    var ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    return ka.every(function (k) { return __hasOwn(b, k) && __deepEq(a[k], b[k]); });
  }
  return false;
}

function __len(v) {
  if (v === null || v === undefined) return undefined;
  if (typeof v === "string" || Array.isArray(v)) return v.length;
  if (v instanceof Map || v instanceof Set) return v.size;
  if (typeof v === "object") return Object.keys(v).length;
  return v.length;
}

function __pathGet(obj, path) {
  var parts = String(path).replace(/\[(\w+)\]/g, ".$1").split(".").filter(function (p) { return p !== ""; });
  var cur = obj;
  for (var i = 0; i < parts.length; i++) {
    if (cur === null || cur === undefined || !(parts[i] in Object(cur))) return { found: false };
    cur = cur[parts[i]];
  }
  return { found: true, value: cur };
}

function Assertion(obj, msg) {
  this._o = obj;
  this._msg = msg;
  this._neg = false;
  this._deep = false;
  this._contains = false;
  this._any = false;
  this._nested = false;
  this._lenMode = false;
}

// Encadenables de lenguaje: no hacen nada, solo se leen mejor.
["to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "but", "does", "still", "also"].forEach(function (w) {
  Object.defineProperty(Assertion.prototype, w, { get: function () { return this; } });
});

Assertion.prototype._assert = function (ok, positive, negative) {
  if (!!ok === this._neg) {
    throw new AssertionError((this._msg ? this._msg + ": " : "") + (this._neg ? negative : positive));
  }
  return this;
};
Assertion.prototype._subject = function () { return this._lenMode ? __len(this._o) : this._o; };

// Propiedades que también se pueden llamar: expect(x).to.include('a') y expect(x).to.include.members([...]).
Assertion.prototype._chainable = function (flag, call) {
  var self = this;
  if (flag) self[flag] = true;
  var fn = function () { return call.apply(self, arguments); };
  return new Proxy(fn, {
    get: function (target, prop) {
      var v = Reflect.get(self, prop);
      return typeof v === "function" ? v.bind(self) : v;
    },
  });
};

Object.defineProperty(Assertion.prototype, "not", { get: function () { this._neg = !this._neg; return this; } });
Object.defineProperty(Assertion.prototype, "deep", { get: function () { this._deep = true; return this; } });
Object.defineProperty(Assertion.prototype, "nested", { get: function () { this._nested = true; return this; } });
Object.defineProperty(Assertion.prototype, "own", { get: function () { return this; } });
Object.defineProperty(Assertion.prototype, "any", { get: function () { this._any = true; return this; } });
Object.defineProperty(Assertion.prototype, "all", { get: function () { this._any = false; return this; } });

var __getters = {
  ok: function () { return this._assert(!!this._o, "expected " + __fmt(this._o) + " to be truthy", "expected " + __fmt(this._o) + " to be falsy"); },
  true: function () { return this._assert(this._o === true, "expected " + __fmt(this._o) + " to be true", "expected " + __fmt(this._o) + " to not be true"); },
  false: function () { return this._assert(this._o === false, "expected " + __fmt(this._o) + " to be false", "expected " + __fmt(this._o) + " to not be false"); },
  null: function () { return this._assert(this._o === null, "expected " + __fmt(this._o) + " to be null", "expected " + __fmt(this._o) + " to not be null"); },
  undefined: function () { return this._assert(this._o === undefined, "expected " + __fmt(this._o) + " to be undefined", "expected " + __fmt(this._o) + " to not be undefined"); },
  NaN: function () { return this._assert(typeof this._o === "number" && isNaN(this._o), "expected " + __fmt(this._o) + " to be NaN", "expected " + __fmt(this._o) + " not to be NaN"); },
  exist: function () { return this._assert(this._o !== null && this._o !== undefined, "expected " + __fmt(this._o) + " to exist", "expected " + __fmt(this._o) + " to not exist"); },
  empty: function () { return this._assert(__len(this._o) === 0, "expected " + __fmt(this._o) + " to be empty", "expected " + __fmt(this._o) + " not to be empty"); },
  finite: function () { return this._assert(typeof this._o === "number" && isFinite(this._o), "expected " + __fmt(this._o) + " to be a finite number", "expected " + __fmt(this._o) + " to not be a finite number"); },
};
Object.keys(__getters).forEach(function (k) { Object.defineProperty(Assertion.prototype, k, { get: __getters[k] }); });

Assertion.prototype.equal = function (v) {
  var o = this._subject();
  var ok = this._deep ? __deepEq(o, v) : o === v;
  return this._assert(ok, "expected " + __fmt(o) + " to " + (this._deep ? "deeply " : "") + "equal " + __fmt(v), "expected " + __fmt(o) + " to not " + (this._deep ? "deeply " : "") + "equal " + __fmt(v));
};
Assertion.prototype.equals = Assertion.prototype.eq = Assertion.prototype.equal;
Assertion.prototype.eql = function (v) {
  return this._assert(__deepEq(this._o, v), "expected " + __fmt(this._o) + " to deeply equal " + __fmt(v), "expected " + __fmt(this._o) + " to not deeply equal " + __fmt(v));
};
Assertion.prototype.eqls = Assertion.prototype.eql;

function __cmp(name, test, word) {
  Assertion.prototype[name] = function (n) {
    var o = this._subject();
    var what = this._lenMode ? "length " + o : __fmt(o);
    return this._assert(test(o, n), "expected " + what + " to be " + word + " " + n, "expected " + what + " to not be " + word + " " + n);
  };
}
__cmp("above", function (a, b) { return a > b; }, "above");
__cmp("below", function (a, b) { return a < b; }, "below");
__cmp("least", function (a, b) { return a >= b; }, "at least");
__cmp("most", function (a, b) { return a <= b; }, "at most");
Assertion.prototype.gt = Assertion.prototype.greaterThan = Assertion.prototype.above;
Assertion.prototype.lt = Assertion.prototype.lessThan = Assertion.prototype.below;
Assertion.prototype.gte = Assertion.prototype.greaterThanOrEqual = Assertion.prototype.least;
Assertion.prototype.lte = Assertion.prototype.lessThanOrEqual = Assertion.prototype.most;
Assertion.prototype.within = function (a, b) {
  var o = this._subject();
  return this._assert(o >= a && o <= b, "expected " + __fmt(o) + " to be within " + a + ".." + b, "expected " + __fmt(o) + " to not be within " + a + ".." + b);
};
Assertion.prototype.closeTo = function (v, delta) {
  return this._assert(Math.abs(this._o - v) <= delta, "expected " + __fmt(this._o) + " to be close to " + v + " +/- " + delta, "expected " + __fmt(this._o) + " not to be close to " + v + " +/- " + delta);
};
Assertion.prototype.approximately = Assertion.prototype.closeTo;

Assertion.prototype._typeIs = function (t) {
  t = String(t).toLowerCase();
  var actual = __type(this._o);
  var article = /^[aeiou]/.test(t) ? "an " : "a ";
  return this._assert(actual === t, "expected " + __fmt(this._o) + " to be " + article + t, "expected " + __fmt(this._o) + " not to be " + article + t);
};
Object.defineProperty(Assertion.prototype, "a", { get: function () { return this._chainable(null, this._typeIs); } });
Object.defineProperty(Assertion.prototype, "an", { get: function () { return this._chainable(null, this._typeIs); } });
Assertion.prototype.instanceof = function (C) {
  return this._assert(this._o instanceof C, "expected " + __fmt(this._o) + " to be an instance of " + (C && C.name), "expected " + __fmt(this._o) + " to not be an instance of " + (C && C.name));
};
Assertion.prototype.instanceOf = Assertion.prototype.instanceof;

Assertion.prototype._include = function (v) {
  var o = this._o;
  var deep = this._deep;
  var ok;
  if (typeof o === "string") ok = o.indexOf(String(v)) >= 0;
  else if (Array.isArray(o)) ok = o.some(function (x) { return deep ? __deepEq(x, v) : x === v; });
  else if (o && typeof o === "object" && v && typeof v === "object") ok = Object.keys(v).every(function (k) { return __hasOwn(o, k) && (deep ? __deepEq(o[k], v[k]) : o[k] === v[k]); });
  else if (o && typeof o === "object") ok = __hasOwn(o, v);
  else ok = false;
  return this._assert(ok, "expected " + __fmt(o) + " to include " + __fmt(v), "expected " + __fmt(o) + " to not include " + __fmt(v));
};
["include", "includes", "contain", "contains"].forEach(function (name) {
  Object.defineProperty(Assertion.prototype, name, { get: function () { return this._chainable("_contains", this._include); } });
});
Assertion.prototype.string = function (s) {
  return this._assert(typeof this._o === "string" && this._o.indexOf(s) >= 0, "expected " + __fmt(this._o) + " to contain " + __fmt(s), "expected " + __fmt(this._o) + " to not contain " + __fmt(s));
};

Assertion.prototype.property = function (name, value) {
  var o = this._o;
  var res = this._nested ? __pathGet(o, name) : (o !== null && o !== undefined && name in Object(o) ? { found: true, value: o[name] } : { found: false });
  if (arguments.length < 2) {
    this._assert(res.found, "expected " + __fmt(o) + " to have property " + __fmt(name), "expected " + __fmt(o) + " to not have property " + __fmt(name));
  } else {
    var ok = res.found && (this._deep ? __deepEq(res.value, value) : res.value === value);
    this._assert(ok, "expected " + __fmt(o) + " to have property " + __fmt(name) + " of " + __fmt(value) + (res.found ? ", but got " + __fmt(res.value) : ""), "expected " + __fmt(o) + " to not have property " + __fmt(name) + " of " + __fmt(value));
  }
  if (!this._neg && res.found) this._o = res.value;
  return this;
};
Assertion.prototype.nestedProperty = function (name, value) { this._nested = true; return arguments.length < 2 ? this.property(name) : this.property(name, value); };

Assertion.prototype.lengthOf = function (n) {
  var l = __len(this._o);
  return this._assert(l === n, "expected " + __fmt(this._o) + " to have a length of " + n + " but got " + l, "expected " + __fmt(this._o) + " to not have a length of " + n);
};
Object.defineProperty(Assertion.prototype, "length", { get: function () { return this._chainable("_lenMode", this.lengthOf); } });

Assertion.prototype.match = function (re) {
  return this._assert(re.test(String(this._o)), "expected " + __fmt(this._o) + " to match " + re, "expected " + __fmt(this._o) + " not to match " + re);
};
Assertion.prototype.matches = Assertion.prototype.match;
Assertion.prototype.oneOf = function (list) {
  var o = this._o, deep = this._deep;
  var ok = list.some(function (x) { return deep ? __deepEq(x, o) : x === o; });
  return this._assert(ok, "expected " + __fmt(o) + " to be one of " + __fmt(list), "expected " + __fmt(o) + " to not be one of " + __fmt(list));
};
Assertion.prototype.keys = function () {
  var want = arguments.length === 1 && typeof arguments[0] === "object" ? (Array.isArray(arguments[0]) ? arguments[0] : Object.keys(arguments[0])) : Array.prototype.slice.call(arguments);
  var have = this._o && typeof this._o === "object" ? Object.keys(this._o) : [];
  var ok = this._any
    ? want.some(function (k) { return have.indexOf(k) >= 0; })
    : want.every(function (k) { return have.indexOf(k) >= 0; }) && (this._contains || have.length === want.length);
  return this._assert(ok, "expected " + __fmt(this._o) + " to have keys " + __fmt(want), "expected " + __fmt(this._o) + " to not have keys " + __fmt(want));
};
Assertion.prototype.key = Assertion.prototype.keys;
Assertion.prototype.members = function (list) {
  var o = Array.isArray(this._o) ? this._o : [];
  var deep = this._deep;
  var has = function (arr, x) { return arr.some(function (y) { return deep ? __deepEq(x, y) : x === y; }); };
  var ok = list.every(function (x) { return has(o, x); }) && (this._contains || (o.length === list.length && o.every(function (x) { return has(list, x); })));
  return this._assert(ok, "expected " + __fmt(this._o) + " to have the same members as " + __fmt(list), "expected " + __fmt(this._o) + " to not have the same members as " + __fmt(list));
};
Assertion.prototype.satisfy = function (fn) {
  return this._assert(fn(this._o), "expected " + __fmt(this._o) + " to satisfy " + (fn.name || "the given function"), "expected " + __fmt(this._o) + " to not satisfy " + (fn.name || "the given function"));
};
Assertion.prototype.throw = function (errLike, msg) {
  var thrown = null;
  try { this._o(); } catch (e) { thrown = e; }
  var ok = thrown !== null;
  if (ok && typeof errLike === "function") ok = thrown instanceof errLike;
  var text = typeof errLike === "string" || errLike instanceof RegExp ? errLike : msg;
  if (ok && text !== undefined) ok = text instanceof RegExp ? text.test(thrown.message) : String(thrown.message).indexOf(text) >= 0;
  return this._assert(ok, "expected function to throw" + (text ? " " + __fmt(text) : ""), "expected function not to throw, but it threw " + __fmt(thrown && thrown.message));
};
Assertion.prototype.throws = Assertion.prototype.Throw = Assertion.prototype.throw;

function __expect(v, msg) { return new Assertion(v, msg); }
__expect.fail = function (msg) { throw new AssertionError(msg || "expect.fail()"); };

// ---------------------------------------------------------------------------
// Respuesta
// ---------------------------------------------------------------------------

function ResponseObj(d) {
  this.code = d.code;
  this.status = d.status || "";
  this.headers = new PropertyList(d.headers || []);
  this.responseTime = d.responseTime || 0;
  this.responseSize = d.responseSize || 0;
  this._body = d.body === undefined || d.body === null ? "" : String(d.body);
}
ResponseObj.prototype.text = function () { return this._body; };
ResponseObj.prototype.json = function () {
  try {
    return JSON.parse(this._body);
  } catch (e) {
    throw new Error("La respuesta no es JSON válido: " + e.message);
  }
};
ResponseObj.prototype.reason = function () { return this.status; };
ResponseObj.prototype.size = function () { return { body: this._body.length, header: 0, total: this.responseSize }; };
ResponseObj.prototype.toJSON = function () { return { code: this.code, status: this.status, headers: this.headers._items, body: this._body, responseTime: this.responseTime }; };
Object.defineProperty(ResponseObj.prototype, "to", { get: function () { return new ResponseAssertion(this); } });

function ResponseAssertion(r) { this._r = r; this._neg = false; }
["to", "be", "have", "and", "with", "that", "is"].forEach(function (w) {
  Object.defineProperty(ResponseAssertion.prototype, w, { get: function () { return this; } });
});
Object.defineProperty(ResponseAssertion.prototype, "not", { get: function () { this._neg = !this._neg; return this; } });
ResponseAssertion.prototype._assert = function (ok, pos, neg) {
  if (!!ok === this._neg) throw new AssertionError(this._neg ? neg : pos);
  return this;
};
ResponseAssertion.prototype.status = function (x) {
  var r = this._r;
  var ok = typeof x === "number" ? r.code === x : String(r.status).toLowerCase() === String(x).toLowerCase();
  return this._assert(ok, "expected response to have status " + (typeof x === "number" ? "code " : "reason ") + __fmt(x) + " but got " + r.code + " " + r.status, "expected response to not have status " + __fmt(x));
};
ResponseAssertion.prototype.header = function (k, v) {
  var ok = this._r.headers.has(k) && (v === undefined || this._r.headers.get(k) === String(v));
  return this._assert(ok, "expected response to have header " + __fmt(k) + (v === undefined ? "" : " with value " + __fmt(v)), "expected response to not have header " + __fmt(k));
};
ResponseAssertion.prototype.body = function (x) {
  var b = this._r.text();
  var ok = x === undefined ? b.length > 0 : x instanceof RegExp ? x.test(b) : typeof x === "object" ? __deepEq(JSON.parse(b), x) : b === String(x);
  return this._assert(ok, "expected response body to match " + __fmt(x), "expected response body not to match " + __fmt(x));
};
ResponseAssertion.prototype.jsonBody = function (path, value) {
  var data;
  try { data = JSON.parse(this._r.text()); } catch (e) { return this._assert(false, "expected response body to be valid JSON", ""); }
  if (path === undefined) return this._assert(true, "", "expected response to not have a JSON body");
  if (typeof path === "object") return this._assert(__deepEq(data, path), "expected response JSON to equal " + __fmt(path), "expected response JSON to not equal " + __fmt(path));
  var res = __pathGet(data, path);
  var ok = res.found && (arguments.length < 2 || __deepEq(res.value, value));
  return this._assert(ok, "expected response JSON to have " + __fmt(path) + (arguments.length < 2 ? "" : " = " + __fmt(value)), "expected response JSON to not have " + __fmt(path));
};
ResponseAssertion.prototype.responseTime = function () { return new Assertion(this._r.responseTime); };
var __classes = {
  ok: [200, 299, "2xx"], success: [200, 299, "2xx"], info: [100, 199, "1xx"], redirection: [300, 399, "3xx"],
  error: [400, 599, "4xx/5xx"], clientError: [400, 499, "4xx"], serverError: [500, 599, "5xx"],
  accepted: [202, 202, "202"], badRequest: [400, 400, "400"], unauthorized: [401, 401, "401"], forbidden: [403, 403, "403"],
  notFound: [404, 404, "404"], rateLimited: [429, 429, "429"],
};
Object.keys(__classes).forEach(function (k) {
  var c = __classes[k];
  Object.defineProperty(ResponseAssertion.prototype, k, {
    get: function () { var code = this._r.code; return this._assert(code >= c[0] && code <= c[1], "expected response code to be " + c[2] + " but found " + code, "expected response code to not be " + c[2] + " but found " + code); },
  });
});
Object.defineProperty(ResponseAssertion.prototype, "json", {
  get: function () {
    var ok = true;
    try { JSON.parse(this._r.text()); } catch (e) { ok = false; }
    return this._assert(ok, "expected response body to be a valid JSON", "expected response body not to be a valid JSON");
  },
});
Object.defineProperty(ResponseAssertion.prototype, "withBody", { get: function () { return this._assert(this._r.text().length > 0, "expected response to have content in body", "expected response to not have content in body"); } });

function __cookies(headers) {
  var jar = {};
  headers.all().forEach(function (h) {
    if (h.key.toLowerCase() !== "set-cookie") return;
    var first = h.value.split(";")[0];
    var i = first.indexOf("=");
    if (i > 0) jar[first.slice(0, i).trim()] = first.slice(i + 1).trim();
  });
  return {
    get: function (n) { return jar[n]; },
    has: function (n) { return __hasOwn(jar, n); },
    toObject: function () { return Object.assign({}, jar); },
  };
}

// ---------------------------------------------------------------------------
// CryptoJS (subconjunto), atob/btoa, uuid
// ---------------------------------------------------------------------------

function WordArray(hex) { this._hex = hex || ""; }
Object.defineProperty(WordArray.prototype, "sigBytes", { get: function () { return this._hex.length / 2; } });
WordArray.prototype.toString = function (enc) { return (enc || CryptoJS.enc.Hex).stringify(this); };
WordArray.prototype.concat = function (w) { this._hex += __wa(w)._hex; return this; };
WordArray.prototype.clone = function () { return new WordArray(this._hex); };

function __wa(x) {
  if (x instanceof WordArray) return x;
  return new WordArray(__native_utf8(x === undefined || x === null ? "" : String(x)));
}
function __latin1ToHex(s) {
  var out = "";
  for (var i = 0; i < s.length; i++) out += ("0" + (s.charCodeAt(i) & 0xff).toString(16)).slice(-2);
  return out;
}
function __hexToLatin1(h) {
  var out = "";
  for (var i = 0; i + 1 < h.length; i += 2) out += String.fromCharCode(parseInt(h.substr(i, 2), 16));
  return out;
}
function __checkB64(hex, input) {
  if (hex === null || hex === undefined) throw new Error("Base64 no válido: " + __fmt(input));
  return hex;
}

var CryptoJS = {
  enc: {
    Hex: { stringify: function (w) { return w._hex; }, parse: function (h) { return new WordArray(String(h).toLowerCase()); } },
    Utf8: { stringify: function (w) { return __native_from_utf8(w._hex); }, parse: function (s) { return new WordArray(__native_utf8(String(s))); } },
    Latin1: { stringify: function (w) { return __hexToLatin1(w._hex); }, parse: function (s) { return new WordArray(__latin1ToHex(String(s))); } },
    Base64: { stringify: function (w) { return __native_b64(w._hex, false); }, parse: function (s) { return new WordArray(__checkB64(__native_unb64(String(s)), s)); } },
    Base64url: { stringify: function (w) { return __native_b64(w._hex, true); }, parse: function (s) { return new WordArray(__checkB64(__native_unb64(String(s)), s)); } },
  },
  lib: {
    WordArray: {
      random: function (n) {
        var h = "";
        for (var i = 0; i < n; i++) h += ("0" + Math.floor(Math.random() * 256).toString(16)).slice(-2);
        return new WordArray(h);
      },
    },
  },
};
[["MD5", "md5"], ["SHA1", "sha1"], ["SHA256", "sha256"], ["SHA384", "sha384"], ["SHA512", "sha512"]].forEach(function (p) {
  CryptoJS[p[0]] = function (m) { return new WordArray(__native_hash(p[1], __wa(m)._hex, "")); };
  CryptoJS["Hmac" + p[0]] = function (m, k) { return new WordArray(__native_hash("hmac-" + p[1], __wa(m)._hex, __wa(k)._hex)); };
});

globalThis.btoa = function (s) { return __native_b64(__latin1ToHex(String(s)), false); };
globalThis.atob = function (s) { return __hexToLatin1(__checkB64(__native_unb64(String(s)), s)); };
globalThis.CryptoJS = CryptoJS;

// ---------------------------------------------------------------------------
// Temporizadores (se ejecutan al terminar el script, en orden de espera)
// ---------------------------------------------------------------------------

globalThis.setTimeout = function (fn, ms) {
  var args = Array.prototype.slice.call(arguments, 2);
  var id = ++__timerSeq;
  __timers.push({ id: id, at: __clock + (Number(ms) || 0), fn: fn, args: args, script: __script });
  return id;
};
globalThis.setInterval = function (fn, ms) {
  var args = Array.prototype.slice.call(arguments, 2);
  var id = ++__timerSeq;
  __timers.push({ id: id, at: __clock + (Number(ms) || 0), fn: fn, args: args, every: Math.max(1, Number(ms) || 0), left: 100, script: __script });
  return id;
};
globalThis.clearTimeout = globalThis.clearInterval = function (id) {
  __timers = __timers.filter(function (t) { return t.id !== id; });
};

// ---------------------------------------------------------------------------
// pm.sendRequest y require
// ---------------------------------------------------------------------------

function __normalizeRequest(req) {
  if (typeof req === "string" || req instanceof Url) return { url: String(req), method: "GET", headers: [], body: null };
  var headers = [];
  var h = req.header || req.headers;
  if (h instanceof PropertyList) headers = h.all();
  else if (Array.isArray(h)) headers = h.map(function (x) { return typeof x === "string" ? new PropertyList([])._parse(x) : { key: String(x.key), value: __toVar(x.value) }; });
  else if (h && typeof h === "object") headers = Object.keys(h).map(function (k) { return { key: k, value: __toVar(h[k]) }; });
  var body = null;
  var b = req.body;
  if (typeof b === "string") body = { mode: "raw", raw: b };
  else if (b && b.mode === "urlencoded") {
    var list = b.urlencoded instanceof PropertyList ? b.urlencoded.all() : Array.isArray(b.urlencoded) ? b.urlencoded : Object.keys(b.urlencoded || {}).map(function (k) { return { key: k, value: b.urlencoded[k] }; });
    body = { mode: "urlencoded", urlencoded: list.map(function (p) { return { key: String(p.key), value: __toVar(p.value) }; }) };
  } else if (b && (b.raw !== undefined || b.mode === "raw")) body = { mode: "raw", raw: typeof b.raw === "string" ? b.raw : JSON.stringify(b.raw) };
  return { url: String(req.url), method: String(req.method || "GET").toUpperCase(), headers: headers, body: body };
}

function __sendRequest(req, callback) {
  var out = JSON.parse(__native_send(JSON.stringify(__normalizeRequest(req))));
  var err = out.error ? new Error(out.error) : null;
  var res = out.error ? null : new ResponseObj(out.response);
  if (typeof callback === "function") {
    callback(err, res);
    return Promise.resolve(res);
  }
  return err ? Promise.reject(err) : Promise.resolve(res);
}

var __builtins = {
  "crypto-js": function () { return CryptoJS; },
  uuid: function () { return { v4: function () { return __native_uuid(); } }; },
  chai: function () { return { expect: __expect, AssertionError: AssertionError }; },
};

function __require(name) {
  name = String(name);
  if (__builtins[name]) return __builtins[name]();
  if (/^npm:/.test(name)) {
    throw new Error("Los paquetes de npm no se descargan en olloView. Copia el código en un paquete de 📦 Paquetes y úsalo con pm.require('@olloview/nombre').");
  }
  var key = name.replace(/^@[^/]+\//, "");
  if (__modules[key]) return __modules[key].exports;
  var code = __hasOwn(__st.packages, key) ? __st.packages[key] : __hasOwn(__st.packages, name) ? __st.packages[name] : undefined;
  if (code === undefined) {
    throw new Error("Paquete no encontrado: «" + name + "». Créalo en 📦 Paquetes o usa uno incluido: crypto-js, uuid, chai.");
  }
  var module = { exports: {} };
  __modules[key] = module;
  var previous = __script;
  __script = "Paquete «" + key + "»";
  try {
    new Function("module", "exports", "require", "pm", "console", code)(module, module.exports, __require, globalThis.pm, globalThis.console);
  } finally {
    __script = previous;
  }
  return module.exports;
}
globalThis.require = __require;

// ---------------------------------------------------------------------------
// Preparación, ejecución y resultado (los llama Rust)
// ---------------------------------------------------------------------------

function __olloSetup(json) {
  __st = JSON.parse(json);
  var hasEnv = __st.environmentName !== null && __st.environmentName !== undefined;
  var globals = new VariableScope(__st.globals);
  var collection = new VariableScope(__st.collection);
  var environment = new VariableScope(__st.environment, { name: hasEnv ? __st.environmentName : undefined, disabled: !hasEnv });
  var locals = __st.locals;
  var lookup = function (k) {
    if (__hasOwn(locals, k)) return locals[k];
    if (environment.has(k)) return environment.get(k);
    if (collection.has(k)) return collection.get(k);
    if (globals.has(k)) return globals.get(k);
    return undefined;
  };
  var variables = {
    get: lookup,
    set: function (k, v) { locals[String(k)] = __toVar(v); },
    unset: function (k) { delete locals[k]; },
    has: function (k) { return lookup(k) !== undefined; },
    toObject: function () { return Object.assign({}, globals.toObject(), collection.toObject(), environment.toObject(), locals); },
    replaceIn: function (s) { return __replaceIn(s, lookup); },
  };
  var pm = {
    info: __st.info,
    globals: globals,
    collectionVariables: collection,
    environment: environment,
    variables: variables,
    iterationData: { get: function () { return undefined; }, has: function () { return false; }, toObject: function () { return {}; }, toJSON: function () { return {}; } },
    request: new RequestObj(__st.request),
    response: __st.response ? new ResponseObj(__st.response) : undefined,
    cookies: __cookies(new PropertyList(__st.response ? __st.response.headers : [])),
    expect: __expect,
    test: function (name, fn) {
      var entry = { name: String(name), passed: true, error: "" };
      __results.tests.push(entry);
      try {
        var r = typeof fn === "function" ? fn() : undefined;
        if (r && typeof r.then === "function") {
          r.then(null, function (e) { entry.passed = false; entry.error = __errMsg(e); });
        }
      } catch (e) {
        entry.passed = false;
        entry.error = __errMsg(e);
      }
      return pm;
    },
    sendRequest: __sendRequest,
    require: __require,
    execution: {
      skipRequest: function () { __results.skipRequest = true; },
      setNextRequest: function (n) { __results.nextRequest = n === null ? null : String(n); },
      location: [__st.info.requestName],
    },
    visualizer: { set: function () { console.info("pm.visualizer no está disponible en olloView."); } },
  };
  pm.test.skip = function (name) { __results.tests.push({ name: String(name), passed: true, skipped: true, error: "" }); return pm; };
  globalThis.pm = pm;

  // API antigua de Postman (colecciones de antes de 2018).
  globalThis.tests = {};
  globalThis.postman = {
    setEnvironmentVariable: function (k, v) { environment.set(k, v); },
    getEnvironmentVariable: function (k) { return environment.get(k); },
    clearEnvironmentVariable: function (k) { environment.unset(k); },
    setGlobalVariable: function (k, v) { globals.set(k, v); },
    getGlobalVariable: function (k) { return globals.get(k); },
    clearGlobalVariable: function (k) { globals.unset(k); },
    setNextRequest: function (n) { pm.execution.setNextRequest(n); },
  };
  globalThis.environment = environment.toObject();
  globalThis.globals = globals.toObject();
  globalThis.request = { url: pm.request.url.toString(), method: pm.request.method, headers: pm.request.headers.toObject(), data: pm.request.body.toString(), name: __st.info.requestName };
  if (pm.response) {
    globalThis.responseBody = pm.response.text();
    globalThis.responseCode = { code: pm.response.code, name: pm.response.status, detail: pm.response.status };
    globalThis.responseTime = pm.response.responseTime;
    globalThis.responseHeaders = pm.response.headers.toObject();
  }

  // Cuántas líneas añade el envoltorio, para dar la línea real de los errores.
  try {
    new Function("pm", "console", "require", "tests", "postman", "return (() => {\nthrow new Error('x');\n})();")();
  } catch (e) {
    var m = /:(\d+)(?::\d+)?\)?\s*$/m.exec(String(e.stack || ""));
    __lineOffset = m ? Number(m[1]) - 1 : 0;
  }
}

function __olloRun(label, code) {
  __script = label;
  var fn;
  try {
    fn = new Function("pm", "console", "require", "tests", "postman", "return (async () => {\n" + code + "\n})();");
  } catch (e) {
    __results.errors.push({ script: label, message: "Error de sintaxis: " + __errMsg(e) });
    return;
  }
  try {
    fn(globalThis.pm, globalThis.console, __require, globalThis.tests, globalThis.postman).then(null, function (e) {
      __results.errors.push({ script: label, message: __errMsg(e) });
    });
  } catch (e) {
    __results.errors.push({ script: label, message: __errMsg(e) });
  }
}

function __olloTick() {
  if (!__timers.length) return false;
  __timers.sort(function (a, b) { return a.at - b.at || a.id - b.id; });
  var t = __timers.shift();
  __clock = t.at;
  if (t.every && --t.left > 0) {
    t.at = __clock + t.every;
    __timers.push(t);
  }
  __script = t.script;
  try {
    t.fn.apply(null, t.args);
  } catch (e) {
    __results.errors.push({ script: t.script, message: __errMsg(e) });
  }
  return true;
}

function __olloFinish() {
  var legacy = globalThis.tests || {};
  Object.keys(legacy).forEach(function (name) {
    __results.tests.push({ name: name, passed: !!legacy[name], error: legacy[name] ? "" : "tests[\"" + name + "\"] es falso" });
  });
  return JSON.stringify({
    globals: __st.globals,
    collection: __st.collection,
    environment: __st.environment,
    locals: __st.locals,
    request: globalThis.pm.request.toJSON(),
    tests: __results.tests,
    console: __results.console,
    errors: __results.errors,
    skipRequest: __results.skipRequest,
    nextRequest: __results.nextRequest === undefined ? "__unchanged__" : __results.nextRequest,
  });
}
