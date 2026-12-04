/*
 * Ultimate Console tab for Steam's Quick Access Menu (Steam + A in Big
 * Picture and in the in-game overlay).
 *
 * uc-agent evaluates this file in Steam's "SharedJSContext" over the CEF
 * DevTools port (see crates/uc-steamui). Plain JavaScript, no build step.
 * `__UC_VERSION__` and `__UC_BINDING__` are filled in by the agent.
 *
 * How it hooks in. Steam's UI is a React app. Older builds were bundled with
 * webpack and exposed `webpackChunksteamui` and `SP_REACT`; current builds
 * load as one ES module (`library.js`) and expose neither. So the script
 * works from what is always there: the React fibers React attaches to every
 * rendered DOM node (`__reactFiber$…`), in this window and in each Steam
 * popup (`g_PopupManager`: the desktop client, Big Picture, overlays).
 *
 *  1. Walk the fiber trees. Every component type seen is a candidate for
 *     Steam's building blocks (Focusable, SliderField …, found by marker
 *     strings in their source) and for the Quick Access Menu itself.
 *  2. The Quick Access Menu is the component whose source mentions
 *     `QuickAccessMenuBrowserView`, or failing that whichever component
 *     renders a `tabs` array of QAM-like tabs ({key, tab, panel}). We wrap
 *     its render function (patching the memo object, so future mounts too,
 *     and the mounted fibers); each render appends our tab to that array.
 *  3. Elements are made without Steam's React: plain element objects whose
 *     `$$typeof` is copied from Steam's own tabs (React 18 and 19 differ).
 *     The panel is a class component, which needs no hooks: React gives it
 *     `this.updater` for setState.
 *  4. With webpack (older Steam) the same things are also looked up in the
 *     module cache, and Steam's React is used when it can be found.
 *
 * Everything Steam-internal is looked up defensively. `window.__uc.health()`
 * reports what was found; the agent logs it and `uc-probe steam-menu run`
 * prints it.
 *
 * The page talks to the agent through a DevTools binding: calling
 * `window[BINDING](json)` raises Runtime.bindingCalled in the agent, which
 * answers by evaluating `window.__uc.reply({...})`.
 */
(() => {
  'use strict';

  const VERSION = '__UC_VERSION__';
  const BINDING = '__UC_BINDING__';
  /** Our Quick Access Menu tab id. Steam's own tabs use small numbers. */
  const TAB_KEY = 7331;
  const TITLE = 'Ultimate Console';

  const previous = window.__uc;
  if (previous && previous.version === VERSION && typeof previous.health === 'function') {
    try {
      previous.ensure();
      return previous.health();
    } catch (e) {
      /* fall through and start over */
    }
  }
  if (previous && typeof previous.dispose === 'function') {
    try {
      previous.dispose();
    } catch (e) {
      /* ignore */
    }
  }

  const uc = {
    version: VERSION,
    patched: false,
    how: null,
    problems: [],
    found: {},
    lastTabRender: 0,
    timers: [],
    undo: [],
    diag: { documents: [], roots: 0, fibers: 0, types: 0, element: null },
  };

  // ---------------------------------------------------------------- bridge

  const pending = new Map();
  let nextId = 1;

  function send(msg) {
    const fn = window[BINDING];
    if (typeof fn !== 'function') throw new Error('Ultimate Console agent is not connected');
    fn(JSON.stringify(msg));
  }

  /** Calls the agent. Resolves with its answer, rejects on error/timeout. */
  function call(method, params) {
    return new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error('the agent did not answer'));
      }, 8000);
      pending.set(id, { resolve, reject, timer });
      try {
        send({ id, method, params: params || {} });
      } catch (e) {
        clearTimeout(timer);
        pending.delete(id);
        reject(e);
      }
    });
  }

  /** Called by the agent with `{id, result}` or `{id, error}`. */
  function reply(msg) {
    const p = msg && pending.get(msg.id);
    if (!p) return;
    pending.delete(msg.id);
    clearTimeout(p.timer);
    if (msg.error != null) p.reject(new Error(String(msg.error)));
    else p.resolve(msg.result);
  }

  /** Events pushed by the agent (`window.__uc.push(name, data)`). */
  const listeners = new Set();
  function push(name, data) {
    for (const l of listeners) {
      try {
        l(name, data);
      } catch (e) {
        /* ignore */
      }
    }
  }

  function log(level, message) {
    try {
      // id 0: no answer wanted.
      send({ id: 0, method: 'log', params: { level, message: String(message) } });
    } catch (e) {
      /* agent not there */
    }
  }

  const reported = new Set();
  function problem(what, err) {
    const text = err ? `${what}: ${err && err.message ? err.message : err}` : what;
    if (reported.has(text)) return;
    reported.add(text);
    uc.problems.push(text);
    if (uc.problems.length > 20) uc.problems.shift();
    log('warn', text);
  }

  // ------------------------------------------------- webpack (older Steam)

  let wpRequire = null;
  let moduleCount = 0;
  let exportsCache = [];

  function webpackRequire() {
    if (wpRequire) return wpRequire;
    const chunks = window.webpackChunksteamui;
    if (!chunks || typeof chunks.push !== 'function') return null;
    try {
      chunks.push([['uc-' + Math.random()], {}, (r) => { wpRequire = r; }]);
    } catch (e) {
      problem('webpack hook failed', e);
    }
    return wpRequire;
  }

  /** Every export of every loaded webpack module; empty without webpack. */
  function allExports() {
    const req = webpackRequire();
    if (!req || !req.c) return exportsCache;
    const ids = Object.keys(req.c);
    if (ids.length === moduleCount) return exportsCache;
    moduleCount = ids.length;
    const out = [];
    for (const id of ids) {
      const m = req.c[id] && req.c[id].exports;
      if (!m || (typeof m !== 'object' && typeof m !== 'function')) continue;
      out.push(m);
      let keys;
      try {
        keys = Object.keys(m);
      } catch (e) {
        continue;
      }
      for (const k of keys) {
        let v;
        try {
          v = m[k];
        } catch (e) {
          continue;
        }
        if (v && (typeof v === 'object' || typeof v === 'function') && v !== m) out.push(v);
      }
    }
    exportsCache = out;
    return out;
  }

  // ------------------------------------------------ ES modules (current Steam)

  /**
   * Exports of Steam's own ES modules. Current Steam loads `library.js` and
   * its `chunk~….js` files as ES modules, so nothing is in a webpack cache;
   * but `import()` of a module that is already loaded hands back its
   * namespace (the same instances, nothing runs again). That reaches Steam's
   * building blocks (SliderField …) even when none is on screen, which the
   * fiber walk can't. Filled in the background; `ensure` picks it up.
   */
  let esmExports = [];
  const esmSeen = new Set();
  let esmBusy = false;
  let esmRounds = 0;

  /** URLs of the scripts Steam has loaded from its own origin. */
  function steamModuleUrls() {
    const urls = new Set();
    const origin = window.location && window.location.origin;
    const mine = (u) => typeof u === 'string' && !!origin && u.startsWith(origin + '/') && /\.m?js(\?|#|$)/.test(u);
    try {
      for (const e of window.performance.getEntriesByType('resource')) if (mine(e.name)) urls.add(e.name);
    } catch (e) {
      /* no resource timing */
    }
    try {
      for (const el of document.querySelectorAll('script[type="module"][src], link[rel="modulepreload"][href]')) {
        const u = el.src || el.href;
        if (mine(u)) urls.add(u);
      }
    } catch (e) {
      /* no DOM */
    }
    return Array.from(urls);
  }

  /** Imports every Steam module not looked at yet and keeps its exports. */
  function loadModuleExports() {
    if (esmBusy) return;
    const load = typeof window.__ucImport === 'function' ? window.__ucImport : (u) => import(u);
    const todo = steamModuleUrls().filter((u) => !esmSeen.has(u));
    if (!todo.length) return;
    esmBusy = true;
    esmRounds++;
    for (const u of todo) esmSeen.add(u);
    const found = [];
    Promise.all(
      todo.map((u) =>
        Promise.resolve()
          .then(() => load(u))
          .then((ns) => {
            if (!ns) return;
            for (const k of Object.keys(ns)) {
              let v;
              try {
                v = ns[k];
              } catch (e) {
                continue;
              }
              if (v && (typeof v === 'object' || typeof v === 'function')) found.push(v);
            }
          })
          .catch(() => {
            /* not a module, or one that fails on its own: skip it */
          }),
      ),
    ).then(() => {
      esmBusy = false;
      if (found.length) esmExports = esmExports.concat(found);
      uc.diag.modules = esmSeen.size;
      uc.diag.moduleExports = esmExports.length;
      // Replaced or disposed meanwhile: don't hook in again.
      if (uc.disposed) return;
      try {
        ensure();
      } catch (e) {
        problem('looking at Steam modules failed', e);
      }
    });
  }

  function findIn(list, pred) {
    for (const e of list) {
      try {
        if (pred(e)) return e;
      } catch (err) {
        /* keep looking */
      }
    }
    return null;
  }

  const fnSource = (f) => {
    try {
      return typeof f === 'function' ? Function.prototype.toString.call(f) : '';
    } catch (e) {
      return '';
    }
  };

  /** Source of a component: plain function, forwardRef or memo. */
  const sourceCache = new WeakMap();
  function componentSource(c, depth) {
    if (!c || (depth || 0) > 3) return '';
    if (typeof c !== 'function' && typeof c !== 'object') return '';
    if (sourceCache.has(c)) return sourceCache.get(c);
    let s = '';
    if (typeof c === 'function') s = fnSource(c);
    else s = fnSource(c.render) || componentSource(c.type, (depth || 0) + 1);
    sourceCache.set(c, s);
    return s;
  }

  // ---------------------------------------------------------------- fibers

  /** Every document Steam's UI renders into: this one and its popups. */
  function documents() {
    const docs = [{ name: 'SharedJSContext', doc: document }];
    try {
      const pm = window.g_PopupManager;
      let entries = [];
      if (pm && pm.m_mapPopups && typeof pm.m_mapPopups.entries === 'function') entries = Array.from(pm.m_mapPopups.entries());
      else if (pm && typeof pm.GetPopups === 'function') entries = Array.from(pm.GetPopups() || []).map((p, i) => [String(i), p]);
      for (const [name, p] of entries) {
        if (/^contextmenu_/.test(name)) continue;
        try {
          const w = p && (p.m_popup || p.window || p.m_window);
          if (w && w.document && w.document !== document) docs.push({ name, doc: w.document });
        } catch (e) {
          /* closed popup */
        }
      }
    } catch (e) {
      /* no popup manager */
    }
    uc.diag.documents = docs.map((d) => d.name);
    return docs;
  }

  /** The React roots (HostRoot fibers) of every document. */
  function rootFibers() {
    const roots = new Set();
    for (const { doc } of documents()) {
      let els;
      try {
        els = doc.querySelectorAll ? doc.querySelectorAll('*') : [];
      } catch (e) {
        continue;
      }
      let fiberKey = null;
      const limit = Math.min(els.length, 20000);
      for (let i = 0; i < limit; i++) {
        const el = els[i];
        if (!fiberKey) {
          fiberKey = Object.keys(el).find((k) => k.startsWith('__reactFiber$') || k.startsWith('__reactContainer$')) || null;
          if (!fiberKey) continue;
          fiberKey = fiberKey.startsWith('__reactContainer$') ? '__reactFiber$' + fiberKey.slice('__reactContainer$'.length) : fiberKey;
        }
        const own = el[fiberKey];
        // Only climb from the top element of each React tree.
        if (!own || (el.parentElement && el.parentElement[fiberKey])) continue;
        let f = own;
        let n = 0;
        while (f.return && n++ < 10000) f = f.return;
        roots.add(f);
      }
    }
    uc.diag.roots = roots.size;
    return Array.from(roots);
  }

  function walkFibers(visit) {
    const stack = rootFibers();
    const seen = new Set();
    let n = 0;
    while (stack.length && n < 500000) {
      const f = stack.pop();
      if (!f || seen.has(f)) continue;
      seen.add(f);
      n++;
      if (visit(f) === false) break;
      if (f.sibling) stack.push(f.sibling);
      if (f.child) stack.push(f.child);
    }
    return n;
  }

  const isQamTab = (t) => t && typeof t === 'object' && 'key' in t && ('panel' in t || 'tab' in t);
  const holdsTabs = (n) => n && n.props && Array.isArray(n.props.tabs) && n.props.tabs.some(isQamTab);

  // ----------------------------------------------------------------- React

  /** Steam's React, when it can be reached (older builds). */
  let realReact = null;
  function findReact() {
    if (realReact) return realReact;
    const r = window.SP_REACT;
    if (r && r.createElement && r.Component) realReact = r;
    else realReact = findIn(allExports(), (e) => e.createElement && e.Component && e.useState);
    return realReact;
  }

  /** `$$typeof` of React elements in this Steam, copied from Steam's own. */
  let ELEMENT = null;
  function learnElement(obj, depth) {
    if (ELEMENT || !obj || typeof obj !== 'object' || (depth || 0) > 3) return;
    if (Array.isArray(obj)) {
      for (const o of obj.slice(0, 10)) learnElement(o, (depth || 0) + 1);
      return;
    }
    const t = obj.$$typeof;
    if (typeof t === 'symbol') {
      const d = t.description || String(t);
      if (/^react\.(transitional\.)?element$/.test(d)) {
        ELEMENT = t;
        uc.diag.element = d;
      }
    }
  }
  const isReact19 = () => !!(ELEMENT && /transitional/.test(ELEMENT.description || ''));

  /** createElement, with Steam's React or by hand. */
  function h(type, props, ...children) {
    const R = findReact();
    if (R) return R.createElement(type, props, ...children);
    if (!ELEMENT) throw new Error('React element format not known yet');
    const p = {};
    let key = null;
    let ref = null;
    if (props) {
      for (const k of Object.keys(props)) {
        if (k === 'key') key = props[k] == null ? null : String(props[k]);
        else if (k === 'ref') ref = props[k];
        else p[k] = props[k];
      }
    }
    if (children.length === 1) p.children = children[0];
    else if (children.length > 1) p.children = children;
    if (type && type.defaultProps) {
      for (const k of Object.keys(type.defaultProps)) if (p[k] === undefined) p[k] = type.defaultProps[k];
    }
    if (ref != null && isReact19()) p.ref = ref;
    return { $$typeof: ELEMENT, type, key, ref, props: p, _owner: null, _store: {} };
  }

  /**
   * Base for class components that works without Steam's React: React only
   * needs `prototype.isReactComponent`, and hands every instance an
   * `updater` for setState.
   */
  function Base(props) {
    this.props = props;
    this.state = {};
  }
  Base.prototype.isReactComponent = {};
  Base.prototype.setState = function setState(partial, callback) {
    if (this.updater) this.updater.enqueueSetState(this, partial, callback, 'setState');
  };
  Base.prototype.forceUpdate = function forceUpdate(callback) {
    if (this.updater) this.updater.enqueueForceUpdate(this, callback, 'forceUpdate');
  };

  // ------------------------------------------------------ Steam components

  /** Steam's UI pieces, found by marker strings in their source. */
  const K = {};
  // Steam's minifier has used "…" and now `…` for string literals.
  const Q = '["\'`]';
  /**
   * Steam's themable wrappers: `…("SliderField",fallback…` in older builds,
   * `e=>{let t=wi(`SliderField`,Aa);return …}` in current ones.
   */
  const looks = (name) => {
    const quoted = new RegExp(Q + name + Q);
    const wrapper = new RegExp('\\(\\s*' + Q + name + Q + '\\s*,');
    return (e) => {
      const s = componentSource(e);
      if (s.includes(name + ',fallback')) return true;
      if (!quoted.test(s)) return false;
      return s.includes('fallback') || wrapper.test(s.slice(0, 200));
    };
  };
  const KIT = {
    // A forwardRef object in React 18 builds, a plain function in React 19
    // ones (`function Rh(e){let{"flow-children":t,onActivate:n,…,
    // focusClassName:i,…}=e`). It takes its props apart first thing, which
    // tells it apart from components that only pass `flow-children` on.
    Focusable: (e) => {
      const s = componentSource(e);
      if (!new RegExp(Q + 'flow-children' + Q).test(s) || !s.includes('onActivate') || !s.includes('focusClassName')) return false;
      if (typeof e === 'object') return true;
      return new RegExp('\\{\\s*' + Q + 'flow-children' + Q + '\\s*:\\s*[A-Za-z_$][\\w$]*\\s*,\\s*onActivate\\s*:\\s*[A-Za-z_$]').test(s.slice(0, 600));
    },
    SliderField: looks('SliderField'),
    ToggleField: looks('ToggleField'),
    // ButtonField: `childrenContainerWidth:"min"`, now `childrenContainerWidth:f??`min``.
    ButtonItem: (e) => looks('ButtonField')(e) || new RegExp('childrenContainerWidth\\s*:\\s*(?:[\\w$]+\\s*\\?\\?\\s*)?' + Q + 'min' + Q).test(componentSource(e)),
    // Field: older builds say "shift-children-below" in it; current ones
    // only pass `shift-children-below` on, so it is known by its props:
    // `function X(e,t){let{…,childrenContainerWidth:l,spacingBetweenLabelAndChild:u,…}=e`.
    Field: (e) => {
      const s = componentSource(e);
      if (s.includes('"shift-children-below"') || /[^A-Za-z]Field,fallback/.test(s)) return true;
      return /^function\s*[\w$]*\s*\(\s*[\w$]+\s*,\s*[\w$]+\s*\)\s*\{\s*let\s*\{[^}]*\bchildrenContainerWidth\s*:[^}]*\bspacingBetweenLabelAndChild\s*:/.test(s.slice(0, 600));
    },
  };

  function resolveKit(candidates) {
    for (const [name, pred] of Object.entries(KIT)) {
      if (!K[name]) K[name] = findIn(candidates, pred);
      uc.found[name] = !!K[name];
    }
  }

  /** The object with OpenQuickAccessMenu / CloseSideMenus, if reachable. */
  function findMenuStore() {
    const isStore = (ms) => ms && typeof ms.OpenQuickAccessMenu === 'function';
    const fromInstance = (inst) => inst && (inst.MenuStore || inst.m_MenuStore);
    const stores = [window.SteamUIStore];
    const router = findIn(allExports(), (e) => e.WindowStore && (e.Navigate || e.NavigationManager));
    if (router) stores.push(router);
    for (const s of stores) {
      try {
        const ws = s && (s.WindowStore || s.m_WindowStore);
        if (!ws) continue;
        for (const inst of [ws.GamepadUIMainWindowInstance, ws.MainWindowInstance]) {
          if (isStore(fromInstance(inst))) return fromInstance(inst);
        }
        for (const mapName of ['m_mapDesiredWindowInstances', 'm_mapAppWindows']) {
          const m = ws[mapName];
          if (!m || typeof m.values !== 'function') continue;
          for (const v of m.values()) {
            for (const inst of Array.isArray(v) ? v : [v]) {
              if (isStore(fromInstance(inst))) return fromInstance(inst);
            }
          }
        }
      } catch (e) {
        /* keep looking */
      }
    }
    return null;
  }

  // ------------------------------------------------------------ the hook

  function findInTree(node, pred, depth) {
    depth = depth || 0;
    if (!node || depth > 80) return null;
    if (Array.isArray(node)) {
      for (const c of node) {
        const r = findInTree(c, pred, depth + 1);
        if (r) return r;
      }
      return null;
    }
    if (typeof node !== 'object') return null;
    try {
      if (pred(node)) return node;
    } catch (e) {
      /* ignore */
    }
    if (node.props) return findInTree(node.props.children, pred, depth + 1);
    return null;
  }

  /** Component elements in a render result, outermost first. */
  function componentElements(node, out, depth) {
    out = out || [];
    depth = depth || 0;
    if (!node || depth > 40 || out.length > 200) return out;
    if (Array.isArray(node)) {
      for (const c of node) componentElements(c, out, depth + 1);
      return out;
    }
    if (typeof node !== 'object') return out;
    if (node.type && typeof node.type !== 'string') out.push(node);
    if (node.props) componentElements(node.props.children, out, depth + 1);
    return out;
  }

  /**
   * Wraps components so `after(args, result)` sees each render. One wrapper
   * per original, so React keeps seeing the same component type and
   * doesn't remount anything.
   */
  function makeWrapper(name, after) {
    const cache = new WeakMap();
    const wrapFn = (orig) => {
      const f = function ucWrapped(...args) {
        const ret = orig.apply(this, args);
        try {
          const r = after(args, ret);
          return r === undefined ? ret : r;
        } catch (e) {
          problem(name, e);
          return ret;
        }
      };
      try {
        Object.assign(f, orig);
      } catch (e) {
        /* ignore */
      }
      f.__ucOriginal = orig;
      return f;
    };
    const wrap = (type) => {
      if (!type || type.__ucOriginal || type.__ucWrapped) return type;
      if (cache.has(type)) return cache.get(type);
      let out = type;
      if (typeof type === 'function' && !(type.prototype && type.prototype.isReactComponent)) {
        out = wrapFn(type);
      } else if (typeof type === 'object' && type.$$typeof && type.type) {
        out = Object.assign({}, type, { type: wrap(type.type), __ucWrapped: true });
      } else if (typeof type === 'object' && type.$$typeof && typeof type.render === 'function') {
        out = Object.assign({}, type, { render: wrapFn(type.render), __ucWrapped: true });
      }
      cache.set(type, out);
      return out;
    };
    return wrap;
  }

  /**
   * Our tab, shaped like Steam's own: `{key, tab, title, strTitle, panel}`
   * plus whatever else Steam's tabs carry (VR placement …), copied from one
   * of them.
   */
  function makeTab(tabs, visible) {
    const template = tabs.find((t) => t && typeof t === 'object' && t.key !== TAB_KEY) || {};
    const tab = {};
    for (const k of Object.keys(template)) {
      if (!['key', 'tab', 'title', 'strTitle', 'panel'].includes(k)) tab[k] = template[k];
    }
    return Object.assign(tab, {
      // Which script made it: a newer one replaces it (see injectInto).
      __ucVersion: VERSION,
      key: TAB_KEY,
      title: TITLE,
      strTitle: TITLE,
      tab: h(TabIcon, null),
      panel: h(Panel, null),
      initialVisibility: visible !== false,
    });
  }

  /** Steam's settings (gear) tab: key 4 in current Steam, or a title like it. */
  const SETTINGS_KEY = 4;
  /** Where our tab goes: right after the settings tab, else at the end. */
  function placeAfterSettings(tabs) {
    let i = tabs.findIndex((t) => t && t.key === SETTINGS_KEY);
    if (i < 0) i = tabs.findIndex((t) => t && /settings|réglages|paramètres|einstellungen|ajustes/i.test(String(t.strTitle || '')));
    return i < 0 ? tabs.length : i + 1;
  }

  /**
   * Adds our tab to Steam's `tabs` array (once), right after the gear. Returns the array that
   * now has it: `tabs` itself, or a copy when Steam froze it (the caller
   * puts the copy in place, if it can).
   */
  function injectInto(tabs, visible) {
    const old = tabs.findIndex((t) => t && t.key === TAB_KEY);
    if (old >= 0 && tabs[old].__ucVersion === VERSION) return tabs;
    for (const t of tabs) {
      learnElement(t && t.panel);
      learnElement(t && t.tab);
      learnElement(t && t.title);
    }
    if (!findReact() && !ELEMENT) {
      problem("can't tell how this Steam builds React elements; tab not added");
      return null;
    }
    const tab = makeTab(tabs, visible);
    // A tab left by an older script (before an update) goes: its panel
    // belongs to code that no longer answers.
    const list = Object.isFrozen(tabs) ? tabs.slice() : tabs;
    if (old >= 0) list.splice(old, 1);
    list.splice(placeAfterSettings(list), 0, tab);
    return list;
  }

  function markShown(where) {
    uc.lastTabRender = Date.now();
    if (!uc.patched) {
      uc.patched = true;
      log('info', `tab added to the Quick Access Menu (${where})`);
    }
  }

  /** Puts our tab into the `tabs` prop found in a render result. */
  function addTab(tree, visible) {
    const holder = findInTree(tree, holdsTabs);
    if (!holder) return false;
    const tabs = injectInto(holder.props.tabs, visible);
    if (!tabs) return false;
    if (tabs !== holder.props.tabs) {
      try {
        holder.props.tabs = tabs;
      } catch (e) {
        return false;
      }
    }
    markShown(uc.how);
    return true;
  }

  /**
   * After-render hooks, three levels deep. Level n looks for the `tabs`
   * holder in what was rendered; failing that it wraps the child
   * components that look like they deal with tabs, whose renders go to
   * level n + 1.
   */
  const levels = [];
  for (let i = 0; i < 3; i++) {
    levels.push(
      makeWrapper(`qam level ${i}`, (args, ret) => {
        const visible = args[0] && typeof args[0].visible === 'boolean' ? args[0].visible : undefined;
        if (addTab(ret, visible) || i + 1 >= levels.length) return ret;
        for (const el of componentElements(ret)) {
          const s = componentSource(el.type);
          if (el.props && (typeof el.props.onFocusNavDeactivated === 'function' || s.includes('tabs'))) {
            const wrapped = levels[i + 1](el.type);
            if (wrapped !== el.type) {
              try {
                el.type = wrapped;
              } catch (e) {
                /* frozen element (dev build); skip */
              }
            }
          }
        }
        return ret;
      }),
    );
  }

  /** Points mounted fibers rendering `orig` at `wrapped`. Returns how many. */
  function swapFiberTypes(orig, wrapped) {
    let count = 0;
    walkFibers((f) => {
      if (f.type === orig) {
        f.type = wrapped;
        if (f.alternate) f.alternate.type = wrapped;
        count++;
        uc.undo.push(() => {
          if (f.type === wrapped) f.type = orig;
          if (f.alternate && f.alternate.type === wrapped) f.alternate.type = orig;
        });
      }
    });
    return count;
  }

  /**
   * Wraps a Quick Access Menu component: a memo or forwardRef object is
   * patched in place (covers future mounts), and mounted fibers are switched.
   */
  function patchComponent(t) {
    if (t && typeof t === 'object' && t.$$typeof && typeof t.type === 'function') {
      const orig = t.type.__ucOriginal || t.type;
      const wrapped = levels[0](orig);
      if (t.type !== wrapped) {
        t.type = wrapped;
        uc.undo.push(() => {
          if (t.type === wrapped) t.type = orig;
        });
      }
      swapFiberTypes(orig, wrapped);
      return true;
    }
    if (t && typeof t === 'object' && t.$$typeof && typeof t.render === 'function') {
      const orig = t.render.__ucOriginal || t.render;
      const wrapped = levels[0](orig);
      if (t.render !== wrapped) {
        t.render = wrapped;
        uc.undo.push(() => {
          if (t.render === wrapped) t.render = orig;
        });
      }
      return true;
    }
    if (typeof t === 'function') {
      const wrapped = levels[0](t);
      if (wrapped === t) return false;
      return swapFiberTypes(t, wrapped) > 0;
    }
    return false;
  }

  /** Component types seen in the fiber trees, and what each scan turned up. */
  const fiberTypes = [];
  const typeSeen = new WeakSet();
  let qamType = null;

  /** Walks the fibers; returns every fiber that receives a QAM-like `tabs` array. */
  function scanFibers() {
    const holders = [];
    uc.diag.fibers = walkFibers((f) => {
      const p = f.memoizedProps;
      if (p && typeof p === 'object') {
        if (!ELEMENT) learnElement(p.children);
        if (Array.isArray(p.tabs) && p.tabs.some(isQamTab)) holders.push(f);
      }
      for (const t of [f.elementType, f.type]) {
        if (!t || (typeof t !== 'function' && typeof t !== 'object') || typeSeen.has(t)) continue;
        typeSeen.add(t);
        fiberTypes.push(t);
        if (!qamType && componentSource(t).includes('QuickAccessMenuBrowserView')) qamType = t;
      }
    });
    uc.diag.types = fiberTypes.length;
    uc.diag.tabLists = holders.length;
    return holders;
  }

  /** Strategy for the tabs holder: wrap the component that renders it. */
  function patchHolderOwner(holderFiber) {
    let owner = holderFiber.return;
    while (owner && !(typeof owner.type === 'function' || (owner.type && typeof owner.type.render === 'function'))) {
      owner = owner.return;
    }
    if (!owner) return false;
    // Prefer the memo / forwardRef object (elementType) so future mounts are covered.
    const et = owner.elementType;
    if (et && typeof et === 'object' && (et.type === owner.type || et.render)) return patchComponent(et);
    return patchComponent(owner.type);
  }

  /**
   * For each fiber holding Steam's `tabs` (current Steam: one component
   * builds the list and passes it down through two more), add our tab to the
   * list on screen now, and wrap the component that renders the holder so
   * every later render gets it too.
   */
  const liveLists = new WeakSet();
  function patchHolders(holders) {
    let any = false;
    for (const f of holders) {
      for (const props of [f.memoizedProps, f.pendingProps, f.alternate && f.alternate.memoizedProps]) {
        if (!props || !Array.isArray(props.tabs)) continue;
        const tabs = injectInto(props.tabs, true);
        if (tabs === props.tabs) {
          any = true;
          markShown('tabs list');
          // On dispose (an update replacing this script), take our tab out
          // of the list on screen again.
          if (!liveLists.has(tabs)) {
            liveLists.add(tabs);
            uc.undo.push(() => {
              const i = tabs.findIndex((t) => t && t.key === TAB_KEY && t.__ucVersion === VERSION);
              if (i >= 0) tabs.splice(i, 1);
            });
          }
        }
      }
      try {
        if (patchHolderOwner(f)) any = true;
      } catch (e) {
        problem('wrapping the tabs list owner failed', e);
      }
    }
    return any;
  }

  let hookedBy = null;
  let kitCount = -1;
  let tries = 0;
  /**
   * Tries to hook the Quick Access Menu; cheap once it has worked. The fiber
   * walk is the heavy part: every call until the tab is in (about once a
   * second), then every fifth (Steam rebuilds the menu when Big Picture
   * restarts) and now and then for Steam components that weren't mounted
   * yet. `force`: the menu is opening, look now.
   */
  function ensure(force) {
    tries++;
    const exportsList = allExports().concat(esmExports);
    const missingKit = Object.keys(KIT).some((k) => !K[k]);
    const wantScan = force === true || !uc.patched || tries % 5 === 0 || (missingKit && tries % 20 === 0);
    const holders = wantScan ? scanFibers() : [];
    // Steam's modules: once at the start, then now and then (Big Picture
    // loads more of them) while a building block is still missing.
    if (!wpRequire && (esmRounds === 0 || (missingKit && tries % 10 === 0 && esmRounds < 30))) loadModuleExports();
    if (kitCount !== exportsList.length + fiberTypes.length) {
      kitCount = exportsList.length + fiberTypes.length;
      resolveKit(exportsList.concat(fiberTypes));
    }
    if (!K.menuStore) K.menuStore = findMenuStore();
    uc.found.MenuStore = !!K.menuStore;
    if (K.menuStore) hookMenuStore(K.menuStore);
    try {
      if (!hookedBy) {
        const fromModule = findIn(
          exportsList,
          (e) => typeof e === 'object' && e.$$typeof && typeof e.type === 'function' && fnSource(e.type).includes('QuickAccessMenuBrowserView'),
        );
        if (fromModule && patchComponent(fromModule)) {
          hookedBy = 'module';
          uc.how = 'QuickAccessMenu component';
        } else if (qamType && patchComponent(qamType)) {
          hookedBy = 'fiber';
          uc.how = 'QuickAccessMenu component';
        }
      }
      const lacking = holders.filter((f) => !f.memoizedProps.tabs.some((t) => t && t.key === TAB_KEY && t.__ucVersion === VERSION));
      if (lacking.length && patchHolders(lacking)) {
        if (!hookedBy) hookedBy = 'fiber';
        if (!uc.how) uc.how = 'tabs list';
        else if (!uc.how.includes('tabs list')) uc.how += ' + tabs list';
      }
    } catch (e) {
      problem('hooking the Quick Access Menu failed', e);
    }
    return !!hookedBy;
  }

  function health() {
    return {
      version: VERSION,
      webpack: !!wpRequire,
      react: !!realReact || !!ELEMENT,
      hooked: !!hookedBy,
      how: uc.how,
      tabShown: uc.patched,
      lastTabRender: uc.lastTabRender,
      found: Object.assign({}, uc.found),
      problems: uc.problems.slice(),
      diag: Object.assign({}, uc.diag),
    };
  }

  /**
   * Looks for the menu again the moment Steam opens it (Steam + A), before
   * it renders, and once more just after: the first time Big Picture shows
   * the Quick Access Menu it mounts it then, and a tab added only by the
   * timer would wait for the next opening to show.
   */
  let hookedStore = null;
  function hookMenuStore(ms) {
    if (hookedStore === ms) return;
    hookedStore = ms;
    const names = new Set();
    for (let o = ms; o && o !== Object.prototype; o = Object.getPrototypeOf(o)) {
      for (const n of Object.getOwnPropertyNames(o)) if (/^(Open|Toggle)(QuickAccess|SideMenu)/.test(n)) names.add(n);
    }
    for (const name of names) {
      let original;
      try {
        original = ms[name];
      } catch (e) {
        continue;
      }
      if (typeof original !== 'function' || original.__ucWrapped) continue;
      const own = Object.prototype.hasOwnProperty.call(ms, name);
      const wrapped = function ucMenuOpening(...args) {
        try {
          ensure(true);
        } catch (e) {
          problem('looking before the menu opened failed', e);
        }
        const result = original.apply(this, args);
        if (!uc.disposed) {
          for (const ms2 of [60, 250, 700]) {
            setTimeout(() => {
              if (uc.disposed) return;
              try {
                ensure(true);
              } catch (e) {
                /* the timer tries again */
              }
            }, ms2);
          }
        }
        return result;
      };
      wrapped.__ucWrapped = true;
      try {
        ms[name] = wrapped;
      } catch (e) {
        continue;
      }
      uc.undo.push(() => {
        if (ms[name] !== wrapped) return;
        if (own) ms[name] = original;
        else delete ms[name];
      });
    }
    uc.diag.menuHooks = Array.from(names);
  }

  /** Opens the Quick Access Menu on our tab. Returns whether it could. */
  function open() {
    const ms = K.menuStore || (K.menuStore = findMenuStore());
    if (!ms) return false;
    try {
      ms.OpenQuickAccessMenu(TAB_KEY);
      return true;
    } catch (e) {
      problem('OpenQuickAccessMenu failed', e);
      return false;
    }
  }

  function closeMenus() {
    try {
      const ms = K.menuStore;
      if (ms && typeof ms.CloseSideMenus === 'function') ms.CloseSideMenus();
    } catch (e) {
      /* ignore */
    }
  }

  function dispose() {
    uc.disposed = true;
    for (const t of uc.timers) clearInterval(t);
    for (const u of uc.undo.reverse()) {
      try {
        u();
      } catch (e) {
        /* ignore */
      }
    }
    for (const p of pending.values()) clearTimeout(p.timer);
    pending.clear();
    if (window.__uc === api) delete window.__uc;
  }

  // ----------------------------------------------------------------- panel

  const CSS = `
    /* Steam's Field reaches out into its parent's padding by
       --field-negative-horizontal-margin (for its focus highlight); give it
       that padding, and keep anything wider from spilling past the panel.
       clip, not hidden: no inner scroller to fight the panel's own. */
    .uc-root { --field-negative-horizontal-margin: 16px; padding: 0 16px 12px; box-sizing: border-box;
      width: 100%; max-width: 100%; overflow-x: clip; font-size: 14px; }
    .uc-nav { display: flex; gap: 4px; padding: 4px 0 8px; }
    .uc-nav .uc-btn { min-width: 0; }
    .uc-nav .uc-btn { flex: 1; padding: 6px 4px; font-size: 12px; font-weight: 600; }
    .uc-title { text-transform: uppercase; font-size: 11px; font-weight: 700; letter-spacing: .04em;
      color: #8b929a; padding: 10px 0 2px; }
    .uc-line { display: flex; justify-content: space-between; align-items: baseline; gap: 8px;
      padding: 4px 0; color: #dcdedf; }
    .uc-line > :first-child { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
    .uc-dim { color: #8b929a; white-space: nowrap; }
    .uc-sub { font-size: 12px; color: #8b929a; padding: 0 0 2px; overflow: hidden; text-overflow: ellipsis;
      white-space: nowrap; }
    .uc-row { display: flex; align-items: center; gap: 6px; padding: 2px 0 6px; min-width: 0; }
    .uc-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: #dcdedf; }
    .uc-value { width: 40px; text-align: right; color: #8b929a; font-size: 13px; }
    .uc-btn { background: rgba(255,255,255,.08); color: #dcdedf; border-radius: 3px; padding: 5px 10px;
      font-size: 13px; cursor: pointer; user-select: none; text-align: center; min-width: 28px;
      overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .uc-btn.uc-wide { flex: 1; }
    .uc-btn.uc-left { text-align: left; }
    .uc-btn.uc-on { background: #1a9fff; color: #fff; }
    .uc-btn.uc-danger { background: rgba(214,62,62,.45); }
    .uc-btn.uc-focus, .uc-btn.gpfocus, .uc-btn:hover { background: #dcdedf; color: #0e141b; }
    .uc-task { padding: 4px 0 2px; }
    .uc-bar { height: 4px; background: rgba(255,255,255,.12); border-radius: 2px; margin: 0 0 8px; }
    .uc-bar > div { height: 100%; background: #1a9fff; border-radius: 2px; }
    .uc-bar.uc-low > div { background: #d63e3e; }
    .uc-error { color: #ff8a8a; padding: 8px 0; }
  `;

  /**
   * Steam may report one press as both onActivate (controller) and
   * onClick (mouse/touch); run the action once.
   */
  function once(fn) {
    let last = 0;
    return (...args) => {
      const now = Date.now();
      if (!fn || now - last < 300) return;
      last = now;
      fn(...args);
    };
  }

  function Focus(props) {
    const { children, onActivate, className, ...rest } = props;
    const run = once(onActivate);
    if (K.Focusable) {
      return h(K.Focusable, Object.assign({ className, onActivate: run, onClick: run, focusClassName: 'uc-focus' }, rest), children);
    }
    return h('div', { className, onClick: run, tabIndex: 0 }, children);
  }

  function Btn({ children, onClick, wide, on, danger, left }) {
    const cls = ['uc-btn', wide && 'uc-wide', on && 'uc-on', danger && 'uc-danger', left && 'uc-left'].filter(Boolean).join(' ');
    return h(Focus, { className: cls, onActivate: onClick }, children);
  }

  function Section({ title, children }) {
    return h('div', null, h('div', { className: 'uc-title' }, title), children);
  }

  /** A row of buttons the D-pad moves across. */
  function Buttons({ children, className }) {
    const cls = className || 'uc-row';
    if (K.Focusable) return h(K.Focusable, { className: cls, 'flow-children': 'row' }, children);
    return h('div', { className: cls }, children);
  }

  function Line({ label, value }) {
    if (K.Field) return h(K.Field, { label, bottomSeparator: 'none' }, h('span', { className: 'uc-dim' }, value));
    return h('div', { className: 'uc-line' }, h('span', null, label), h('span', { className: 'uc-dim' }, value));
  }

  /**
   * Volume-style 0..1 slider: Steam's SliderField, or one line
   * `name  45%  [−] [+]`, with `extra` (the mute button) at the end.
   */
  function Slider({ label, value, onChange, extra }) {
    const pct = Math.round((value || 0) * 100);
    if (K.SliderField) {
      const slider = h(K.SliderField, {
        label,
        value: pct,
        min: 0,
        max: 100,
        step: 5,
        showValue: true,
        valueSuffix: '%',
        bottomSeparator: 'none',
        onChange: (v) => onChange(Math.max(0, Math.min(100, v)) / 100),
      });
      return extra ? h('div', null, slider, h(Buttons, null, extra)) : slider;
    }
    return h(
      Buttons,
      null,
      h('span', { className: 'uc-label' }, label),
      h('span', { className: 'uc-value' }, pct + '%'),
      h(Btn, { onClick: () => onChange(Math.max(0, pct - 5) / 100) }, '−'),
      h(Btn, { onClick: () => onChange(Math.min(100, pct + 5) / 100) }, '+'),
      extra || null,
    );
  }

  function Toggle({ label, checked, onChange }) {
    if (K.ToggleField) return h(K.ToggleField, { label, checked: !!checked, bottomSeparator: 'none', onChange: (v) => onChange(!!v) });
    return h(Buttons, null, h(Btn, { wide: true, on: checked, onClick: () => onChange(!checked) }, `${label}: ${checked ? 'On' : 'Off'}`));
  }

  function Action({ label, button, description, onClick, disabled }) {
    if (K.ButtonItem) {
      return h(K.ButtonItem, { label, description, layout: 'below', bottomSeparator: 'none', disabled, onClick }, button);
    }
    return h(
      'div',
      null,
      label && h('div', { className: 'uc-line' }, h('span', null, label)),
      description && h('div', { className: 'uc-sub' }, description),
      h(Buttons, null, h(Btn, { wide: true, onClick: disabled ? () => {} : onClick }, button)),
    );
  }

  /** Steam-style percentage bar (batteries). */
  function Bar({ fraction, low }) {
    if (fraction == null) return null;
    return h('div', { className: 'uc-bar' + (low ? ' uc-low' : '') }, h('div', { style: { width: Math.round(fraction * 100) + '%' } }));
  }

  /** The tab's pages, in the order of the row at the top. */
  const PAGES = [
    ['sound', 'Sound'],
    ['windows', 'Windows'],
    ['system', 'System'],
    ['battery', 'Battery'],
  ];
  /** The page last shown, so the tab reopens where it was left. */
  let lastPage = 'sound';

  /**
   * The tab's content. A class component: it needs no hooks, so it works
   * without access to Steam's React.
   */
  class Panel extends Base {
    constructor(props) {
      super(props);
      this.state = { data: null, error: null, armed: null, page: lastPage };
      /** Values the user just set, kept for a moment so a stale poll doesn't undo them. */
      this.overrides = new Map();
      /** Slider calls in flight, one per slider. */
      this.throttled = new Map();
      this.alive = false;
      this.root = null;
      this.setRoot = (el) => {
        this.root = el;
      };
      this.onPush = (name) => {
        if (name === 'refresh') this.refresh();
      };
    }

    componentDidMount() {
      this.alive = true;
      listeners.add(this.onPush);
      this.tick();
    }

    componentWillUnmount() {
      this.alive = false;
      clearTimeout(this.timer);
      clearTimeout(this.armTimer);
      listeners.delete(this.onPush);
    }

    /** On screen right now (the menu is open on this tab)? */
    shown() {
      const el = this.root;
      if (!el) return true;
      if (!el.isConnected) return false;
      const doc = el.ownerDocument;
      return el.getClientRects().length > 0 && (!doc || doc.visibilityState !== 'hidden');
    }

    async tick() {
      if (!this.alive) return;
      if (this.shown()) await this.refresh();
      if (this.alive) this.timer = setTimeout(() => this.tick(), 1000);
    }

    async refresh() {
      try {
        const data = await call('state');
        if (this.alive) this.setState({ data, error: null });
      } catch (e) {
        if (this.alive) this.setState({ error: e.message || String(e) });
      }
    }

    override(key, fallback) {
      const o = this.overrides.get(key);
      return o && Date.now() - o.at < 1500 ? o.value : fallback;
    }

    setOverride(key, value) {
      this.overrides.set(key, { value, at: Date.now() });
      this.forceUpdate();
    }

    showPage(page) {
      lastPage = page;
      this.setState({ page, armed: null });
    }

    /** Two presses within 3 s: the first arms, the second does it. */
    confirm(key, action) {
      clearTimeout(this.armTimer);
      if (this.state.armed === key) {
        this.setState({ armed: null });
        action();
      } else {
        this.setState({ armed: key });
        this.armTimer = setTimeout(() => this.alive && this.setState({ armed: null }), 3000);
      }
    }

    act(method, params, after) {
      return call(method, params)
        .then(() => {
          if (after) after();
          return this.refresh();
        })
        .catch((e) => this.alive && this.setState({ error: e.message || String(e) }));
    }

    /** Sliders send at most one change per 80 ms, always the latest. */
    sendThrottled(key, method, params) {
      const entry = this.throttled.get(key) || { busy: false, next: null };
      this.throttled.set(key, entry);
      entry.next = { method, params };
      if (entry.busy) return;
      const pump = () => {
        const job = entry.next;
        entry.next = null;
        if (!job) {
          entry.busy = false;
          return;
        }
        entry.busy = true;
        call(job.method, job.params)
          .catch((e) => this.alive && this.setState({ error: e.message || String(e) }))
          .finally(() => setTimeout(pump, 80));
      };
      pump();
    }

    render() {
      try {
        const { data, error } = this.state;
        const kids = [h('style', { key: 'css' }, CSS)];
        if (error && !data) {
          kids.push(h('div', { key: 'err', className: 'uc-error' }, `Can't reach Ultimate Console: ${error}`));
        } else if (!data) {
          kids.push(h('div', { key: 'wait', className: 'uc-sub', style: { padding: '16px 0' } }, 'Loading…'));
        } else {
          kids.push(...sections(data, this));
          if (error) kids.push(h('div', { key: 'err2', className: 'uc-error' }, error));
        }
        return h('div', { className: 'uc-root', ref: this.setRoot }, kids);
      } catch (e) {
        problem('the tab failed to draw', e);
        return h('div', { className: 'uc-error' }, `Ultimate Console: ${e.message || e}`);
      }
    }
  }

  /** Steam's own virtual devices for Remote Play; not something to pick. */
  const isStreamingDevice = (d) => /steam streaming/i.test(d.name || '');

  /** The row of pages at the top, then the chosen page. */
  function sections(s, panel) {
    const page = PAGES.some(([id]) => id === panel.state.page) ? panel.state.page : 'sound';
    const nav = h(
      Buttons,
      { key: 'nav', className: 'uc-nav' },
      PAGES.map(([id, label]) => h(Btn, { key: id, on: id === page, onClick: () => panel.showPage(id) }, label)),
    );
    const body = { sound: soundPage, windows: windowsPage, system: systemPage, battery: batteryPage }[page](s, panel);
    return [nav, h('div', { key: 'page-' + page }, body)];
  }

  function soundPage(s, panel) {
    const out = [];
    const ov = (key, fallback) => panel.override(key, fallback);
    if (s.volume) {
      const muted = ov('mute', s.volume.muted);
      out.push(
        h(Slider, {
          key: 'master',
          label: 'Volume',
          value: ov('master', s.volume.level),
          onChange: (v) => {
            panel.setOverride('master', v);
            panel.sendThrottled('master', 'setVolume', { level: v });
          },
          extra: h(
            Btn,
            {
              on: muted,
              onClick: () => {
                panel.setOverride('mute', !muted);
                panel.act('setMuted', { muted: !muted });
              },
            },
            muted ? 'Muted' : 'Mute',
          ),
        }),
      );
    } else {
      out.push(h('div', { key: 'novol', className: 'uc-sub' }, s.volumeError || 'No audio output'));
    }

    const outputs = (s.outputs || []).filter((d) => d.default || !isStreamingDevice(d));
    if (outputs.length > 1) {
      out.push(h('div', { key: 'out-t', className: 'uc-title' }, 'Output'));
      for (const d of outputs) {
        out.push(
          h(
            Buttons,
            { key: 'out-' + d.id },
            h(Btn, { wide: true, left: true, on: d.default, onClick: () => !d.default && panel.act('setOutput', { id: d.id }) }, (d.default ? '✓ ' : '') + d.name),
          ),
        );
      }
    }

    const apps = s.apps || [];
    if (apps.length) {
      out.push(h('div', { key: 'apps-t', className: 'uc-title' }, 'Apps'));
      for (const app of apps) {
        const key = 'app' + app.pid;
        out.push(
          h(Slider, {
            key,
            label: app.name + (app.muted ? ' (muted)' : ''),
            value: ov(key, app.level),
            onChange: (v) => {
              panel.setOverride(key, v);
              panel.sendThrottled(key, 'setAppVolume', { pid: app.pid, level: v });
            },
          }),
        );
      }
    }
    return out;
  }

  function windowsPage(s, panel) {
    const armed = panel.state.armed;
    const tasks = s.tasks || [];
    if (tasks.length === 0) return [h('div', { key: 'none', className: 'uc-sub', style: { paddingTop: 8 } }, 'No other windows are open.')];
    return tasks.map((t) =>
      h(
        'div',
        { key: t.hwnd, className: 'uc-task' },
        h('div', { className: 'uc-line' }, h('span', null, t.title)),
        h('div', { className: 'uc-sub' }, t.detail),
        h(
          Buttons,
          null,
          h(Btn, { wide: true, onClick: () => panel.act('switchTo', { hwnd: t.hwnd }, closeMenus) }, 'Switch to'),
          h(Btn, { onClick: () => panel.act('closeWindow', { hwnd: t.hwnd }) }, 'Close'),
          h(
            Btn,
            {
              danger: armed === 'kill' + t.pid,
              onClick: () => panel.confirm('kill' + t.pid, () => panel.act('endProcess', { pid: t.pid })),
            },
            armed === 'kill' + t.pid ? 'Sure?' : 'End',
          ),
        ),
      ),
    );
  }

  function systemPage(s, panel) {
    const host = s.host || {};
    const sys = s.system || {};
    const out = [h(Line, { key: 'mode', label: 'Mode', value: host.mode || 'Unknown' })];
    if (host.tv) out.push(h(Line, { key: 'tv', label: 'TV', value: host.tv }));
    if (host.gaming) {
      const armed = panel.state.armed === 'leave';
      out.push(
        h(
          Buttons,
          { key: 'leave' },
          h(Btn, { wide: true, danger: armed, onClick: () => panel.confirm('leave', () => panel.act('leaveGaming')) }, armed ? 'Press again to leave' : 'Leave gaming mode'),
        ),
      );
    }
    out.push(
      h('div', { key: 'perf-t', className: 'uc-title' }, 'Performance'),
      h(Line, { key: 'cpu', label: 'CPU', value: sys.cpu || '—' }),
      h(Line, { key: 'gpu', label: 'GPU', value: sys.gpu || '—' }),
      h(Line, { key: 'ram', label: 'Memory', value: sys.ram || '—' }),
    );
    if (s.display) out.push(h(Line, { key: 'disp', label: 'Display', value: s.display }));
    return out;
  }

  function batteryPage(s, panel) {
    const bats = s.batteries;
    const out = [];
    if (bats == null) out.push(h('div', { key: 'scan', className: 'uc-sub', style: { paddingTop: 8 } }, 'Reading devices…'));
    else if (bats.length === 0) out.push(h('div', { key: 'none', className: 'uc-sub', style: { paddingTop: 8 } }, 'No wireless devices with a battery.'));
    for (const b of bats || []) {
      out.push(
        h(
          'div',
          { key: b.name },
          h(Line, { label: b.name, value: [b.level, b.power].filter(Boolean).join(' · ') }),
          h(Bar, { fraction: b.fraction, low: b.low }),
        ),
      );
    }
    out.push(h(Buttons, { key: 'rescan' }, h(Btn, { wide: true, onClick: () => panel.act('rescanBatteries') }, 'Read again')));
    return out;
  }

  /** Tab-strip icon: a controller. */
  function TabIcon() {
    return h(
      'svg',
      { viewBox: '0 0 24 24', fill: 'currentColor', style: { width: '62%', height: '62%', display: 'block', margin: 'auto' } },
      h('path', {
        fillRule: 'evenodd',
        d:
          'M7 6h10a5 5 0 0 1 4.9 6l-1 5a3 3 0 0 1-5.2 1.4L13.6 16h-3.2l-2.1 2.4A3 3 0 0 1 3.1 17l-1-5A5 5 0 0 1 7 6z' +
          'M7.25 9v1.75H5.5v1.5h1.75V14h1.5v-1.75h1.75v-1.5H8.75V9z' +
          'M16 9.25a1 1 0 1 0 0 2a1 1 0 1 0 0-2z' +
          'M18 11.75a1 1 0 1 0 0 2a1 1 0 1 0 0-2z',
      }),
    );
  }

  // ------------------------------------------------------------------ start

  const api = { version: VERSION, reply, push, health, ensure, open, closeMenus, dispose, call };
  window.__uc = api;

  try {
    ensure();
  } catch (e) {
    problem('first look failed', e);
  }
  // Big Picture opens later than the shared context, and Steam can rebuild
  // the menu; keep trying until hooked, then just keep the kit fresh.
  // Once a second for the first minute or until the tab is in, then every
  // three seconds (opening the menu also looks, see hookMenuStore).
  let ticks = 0;
  uc.timers.push(
    setInterval(() => {
      ticks++;
      if ((uc.patched || ticks > 60) && ticks % 3 !== 0) return;
      try {
        ensure();
      } catch (e) {
        problem('retry failed', e);
      }
    }, 1000),
  );
  return health();
})();
