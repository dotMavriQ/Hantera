// Hantera emoji slot: pick, type, paste or get suggested an emoji, and hold it to tint.
//
// Keyboard: focus stays in the search box while the arrow keys walk the grid
// (aria-activedescendant), so nobody tabs through 1,900 emoji. Typing on the
// slot jumps into search. Holding Enter/Space on the slot opens the tint slider.
// Pointer: tap the slot to open the picker; press and hold, then slide sideways,
// to shift the hue in one gesture. Right-click opens the slider too.
(() => {
  const coarse = matchMedia("(pointer: coarse)").matches;
  const buzz = (ms) => navigator.vibrate && navigator.vibrate(ms);
  const store = {
    get: (k, d) => { try { return JSON.parse(localStorage.getItem(k)) ?? d; } catch { return d; } },
    set: (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch {} },
  };


  // ── Data ────────────────────────────────────────────────────────────────
  let data = null;
  let loading = null;
  const names = new Map();
  const load = () =>
    (loading ??= fetch("/static/emoji.json")
      .then((r) => r.json())
      .then((d) => {
        d.all = d.groups.flatMap((g) => g.e);
        for (const [e, label, extra] of d.all) names.set(e, label);
        d.words = d.all.map(([, label, extra]) => ({ label: label.split(/[\s:,-]+/), extra: extra.split(" ") }));
        data = d;
        return d;
      }));
  // Warm the data up as soon as the browser is idle, so the first open is instant.
  (window.requestIdleCallback || setTimeout)(() => load());

  const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
  const isEmoji = (g) => /\p{Extended_Pictographic}|\p{Regional_Indicator}|⃣/u.test(g);
  const graphemes = (s) => [...segmenter.segment(s)].map((x) => x.segment);
  const firstEmoji = (s) => graphemes(s).find(isEmoji) ?? null;
  const nameOf = (e) => names.get(e) || names.get(e.replace(/️/g, "")) || "emoji";

  // Free-text search: every word must match; label hits beat tag hits beat substrings.
  function search_(q, limit = 96) {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length || !data) return [];
    const hits = [];
    data.all.forEach(([e, label, extra], i) => {
      let score = 0;
      for (const w of words) {
        const s = scoreWord(w, data.words[i], label, extra);
        if (!s) return;
        score += s;
      }
      hits.push([score, i, e]);
    });
    return hits.sort((a, b) => b[0] - a[0] || a[1] - b[1]).slice(0, limit).map((h) => h[2]);
  }
  function scoreWord(w, words, label, extra) {
    if (words.label.includes(w)) return 6;
    if (words.label.some((x) => x.startsWith(w))) return 4;
    if (words.extra.includes(w)) return 3;
    if (words.extra.some((x) => x.startsWith(w))) return 2;
    if (label.includes(w) || extra.includes(w)) return 1;
    return 0;
  }

  // Title suggestions: whole words only, so "Take out the recycling" means ♻️, not 🥡.
  const STOP = new Set("the a an and or of to for in on at my our your with from up out off do get go make take be is it this that some new more".split(" "));
  function suggest(text, limit = 6) {
    if (!data) return [];
    const words = text.toLowerCase().match(/[\p{L}\p{N}]+/gu)?.filter((w) => w.length > 2 && !STOP.has(w)) ?? [];
    if (!words.length) return [];
    const forms = words.flatMap((w) => (w.endsWith("s") && w.length > 3 ? [w, w.slice(0, -1)] : [w]));
    const scores = new Map();
    data.all.forEach(([e], i) => {
      const { label, extra } = data.words[i];
      let s = 0;
      for (const w of forms) {
        if (label.includes(w)) s += label.length === 1 ? 5 : 4;
        else if (extra.includes(w)) s += 2;
      }
      if (s) scores.set(e, s - i / 1e5);
    });
    return [...scores].sort((a, b) => b[1] - a[1]).slice(0, limit).map((x) => x[0]);
  }

  // Shared with other scripts (the list item field uses suggest to give "milk" a 🥛).
  window.hanteraEmoji = { load, suggest };

  function init(root) {
  if (root.dataset.ready) return;
  root.dataset.ready = "1";
  const $ = (s) => root.querySelector(s);
  const form = root.closest("form");
  const slot = $("[data-emoji-slot]");
  const preview = $("[data-emoji-preview]");
  const nameEl = $("[data-emoji-name]");
  const title = $("[data-emoji-title]");
  const value = $("[data-emoji-value]");
  const hueInput = $("[data-emoji-hue]");
  const suggestEl = $("[data-emoji-suggest]");
  const panel = $("[data-emoji-panel]");
  const search = $("[data-emoji-search]");
  const grid = $("[data-emoji-grid]");
  const groupsEl = $("[data-emoji-groups]");
  const tint = $("[data-tint]");
  const tintRange = $("[data-tint-range]");
  const tintPreview = $("[data-tint-preview]");
  const tintStrip = $("[data-tint-strip]");
  const tintLabel = $("[data-tint-label]");
  const tintTip = $("[data-tint-tip]");
  // ── The chosen emoji ────────────────────────────────────────────────────
  // The emoji shown before one is chosen, per kind: {"routine": "🔁", ...} or {"default": "🛒"}.
  const KIND_DEFAULT = JSON.parse(root.dataset.defaults || '{"default":"✨"}');
  let chosen = value.value || null; // the emoji that will be saved, or null for the kind's default
  let picked = !!chosen; // the person chose it themselves (suggestions stop overriding it)
  let hue = Number(hueInput.value) || 0;

  function show() {
    // Cards: "How often?" decides the kind. Lists: a kind switch of their own.
    const often = form.querySelector("[name=often]:checked")?.value;
    const kind = often ? ({ once: "task", count: "habit" }[often] ?? "routine")
      : form.querySelector("[name=kind]:checked")?.value ?? "default";
    const e = chosen ?? KIND_DEFAULT[kind] ?? KIND_DEFAULT.default ?? Object.values(KIND_DEFAULT)[0];
    preview.textContent = e;
    tintPreview.textContent = e;
    preview.toggleAttribute("data-default", !chosen);
    value.value = chosen ?? "";
    nameEl.textContent = chosen ? `Emoji: ${nameOf(chosen)}${hue ? `, tinted ${hue}°` : ""}` : "Emoji: none chosen";
    for (const el of [preview, tintPreview]) el.style.setProperty("--hue", `${hue}deg`);
    renderStrip(e);
    suggestEl.querySelectorAll("[data-e]").forEach((b) => b.setAttribute("aria-pressed", b.dataset.e === chosen));
    tintTip.hidden = !chosen || store.get("hantera.tinted", false);
  }

  function choose(e, { manual = true } = {}) {
    if (chosen !== e) setHue(0, { quiet: true });
    chosen = e;
    picked = picked || manual;
    if (manual) {
      const recent = [e, ...store.get("hantera.recent", []).filter((x) => x !== e)].slice(0, 24);
      store.set("hantera.recent", recent);
    }
    show();
  }

  // ── Suggestions under the title ─────────────────────────────────────────
  let suggestTimer;
  function refreshSuggestions() {
    clearTimeout(suggestTimer);
    suggestTimer = setTimeout(async () => {
      await load();
      const list = suggest(title.value);
      if (!picked) {
        chosen = list[0] ?? null;
        show();
      }
      suggestEl.replaceChildren(
        ...list.map((e, i) => {
          const b = document.createElement("button");
          b.type = "button";
          b.dataset.e = e;
          b.tabIndex = i === 0 ? 0 : -1; // one tab stop; arrows move within
          b.className = "emoji eopt size-11 shrink-0 aria-pressed:bg-sunken aria-pressed:ring-2 aria-pressed:ring-line-strong";
          b.textContent = e;
          b.setAttribute("aria-label", nameOf(e));
          b.setAttribute("aria-pressed", e === chosen);
          return b;
        }),
      );
    }, 90);
  }
  suggestEl.addEventListener("click", (ev) => {
    const b = ev.target.closest("[data-e]");
    if (b) { choose(b.dataset.e); buzz(8); }
  });
  suggestEl.addEventListener("keydown", (ev) => {
    if (!["ArrowLeft", "ArrowRight"].includes(ev.key)) return;
    const items = [...suggestEl.querySelectorAll("[data-e]")];
    const i = items.indexOf(document.activeElement);
    const next = items[(i + (ev.key === "ArrowRight" ? 1 : -1) + items.length) % items.length];
    items.forEach((b) => (b.tabIndex = b === next ? 0 : -1));
    next?.focus();
    ev.preventDefault();
  });

  // An emoji typed or pasted into the title hops into the slot.
  title.addEventListener("input", () => {
    if (/^\s/.test(title.value)) title.value = title.value.trimStart(); // e.g. the space typed after an emoji
    const parts = graphemes(title.value);
    const at = parts.findIndex(isEmoji);
    if (at >= 0) {
      const e = parts[at];
      const before = parts.slice(0, at).join("");
      const after = parts.slice(at + 1).join("");
      title.value = (before + after).replace(/^\s+/, "").replace(/\s{2,}/g, " ");
      const caret = Math.max(0, before.replace(/^\s+/, "").length);
      title.setSelectionRange(caret, caret);
      load().then(() => choose(e));
      buzz(8);
    }
    refreshSuggestions();
  });
  form.addEventListener("change", (ev) => { if (ev.target.name === "kind") show(); });

  // ── The picker panel ────────────────────────────────────────────────────
  let options = [];
  let active = -1;

  function option(e, id) {
    const o = document.createElement("div");
    o.className = "eopt emoji";
    o.id = `eo-${id}`;
    o.setAttribute("role", "option");
    o.setAttribute("aria-label", nameOf(e));
    o.dataset.e = e;
    o.textContent = e;
    return o;
  }
  function section(name, list, offset, id) {
    const sec = document.createElement("section");
    sec.className = "egroup";
    if (id) sec.id = id;
    sec.setAttribute("role", "group");
    sec.setAttribute("aria-label", name);
    const h = document.createElement("h3");
    h.className = "sticky top-0 z-[1] bg-surface/95 px-1 pb-1 pt-2 text-xs font-bold uppercase tracking-wider text-muted backdrop-blur";
    h.textContent = name;
    h.setAttribute("aria-hidden", "true");
    const g = document.createElement("div");
    g.className = "grid grid-cols-[repeat(auto-fill,minmax(2.75rem,1fr))] gap-0.5";
    g.append(...list.map((e, i) => option(e, offset + i)));
    sec.append(h, g);
    return sec;
  }

  function renderBrowse() {
    const recent = store.get("hantera.recent", []);
    const blocks = [];
    let n = 0;
    if (recent.length) { blocks.push(section("Recent", recent, n, "eg-recent")); n += recent.length; }
    data.groups.forEach((g, gi) => {
      blocks.push(section(g.name, g.e.map((x) => x[0]), n, `eg-${gi}`));
      n += g.e.length;
    });
    grid.replaceChildren(...blocks);
    groupsEl.replaceChildren(
      ...[...(recent.length ? [["Recent", "🕘", "eg-recent"]] : []), ...data.groups.map((g, gi) => [g.name, g.icon, `eg-${gi}`])].map(([name, icon, target]) => {
        const b = document.createElement("button");
        b.type = "button";
        b.tabIndex = -1; // search already reaches everything; these are a pointer shortcut
        b.className = "egroup-btn emoji grid size-9 place-items-center rounded-lg text-xl";
        b.textContent = icon;
        b.title = name;
        b.dataset.target = target;
        return b;
      }),
    );
    collect();
  }

  function renderResults(q) {
    const typed = firstEmoji(q);
    const list = search_(q);
    const all = typed ? [typed, ...list.filter((e) => e !== typed)] : list;
    if (!all.length) {
      grid.replaceChildren(Object.assign(document.createElement("p"), {
        className: "p-6 text-center text-sm text-muted",
        textContent: "No match. Any emoji works — paste one or use your emoji keyboard.",
      }));
    } else {
      grid.replaceChildren(section(typed ? "Use this" : "Results", all, 0));
    }
    collect();
    setActive(all.length ? 0 : -1);
  }

  function collect() {
    options = [...grid.querySelectorAll("[role=option]")];
    active = -1;
    search.removeAttribute("aria-activedescendant");
  }

  function setActive(i) {
    options[active]?.classList.remove("is-active");
    active = i;
    const o = options[i];
    if (!o) { search.removeAttribute("aria-activedescendant"); return; }
    o.classList.add("is-active");
    search.setAttribute("aria-activedescendant", o.id);
    o.scrollIntoView({ block: "nearest" });
  }

  // Up/Down go to the option in the next row that sits closest horizontally.
  function vertical(dir) {
    if (active < 0) return setActive(dir > 0 ? 0 : -1);
    const cur = options[active].getBoundingClientRect();
    let j = active + dir;
    while (options[j] && Math.abs(options[j].getBoundingClientRect().top - cur.top) < 4) j += dir;
    if (!options[j]) return dir < 0 ? setActive(-1) : undefined;
    const rowTop = options[j].getBoundingClientRect().top;
    let best = j;
    for (let k = j; options[k] && Math.abs(options[k].getBoundingClientRect().top - rowTop) < 4; k += dir) {
      if (Math.abs(options[k].getBoundingClientRect().left - cur.left) < Math.abs(options[best].getBoundingClientRect().left - cur.left)) best = k;
    }
    setActive(best);
  }

  async function openPanel(query = "") {
    panel.hidden = false;
    slot.setAttribute("aria-expanded", "true");
    search.value = query;
    await load();
    query ? renderResults(query) : renderBrowse();
    if (!coarse || query) {
      search.focus();
      search.setSelectionRange(query.length, query.length);
    }
    panel.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }
  function closePanel({ focusSlot = false } = {}) {
    panel.hidden = true;
    slot.setAttribute("aria-expanded", "false");
    if (focusSlot) slot.focus();
  }
  const togglePanel = () => (panel.hidden ? openPanel() : closePanel());

  search.addEventListener("input", () => (search.value.trim() ? renderResults(search.value) : renderBrowse()));
  search.addEventListener("keydown", (ev) => {
    const cols = () => {
      const top = options[Math.max(active, 0)]?.getBoundingClientRect().top;
      return options.filter((o) => Math.abs(o.getBoundingClientRect().top - top) < 4).length || 1;
    };
    switch (ev.key) {
      case "ArrowDown": vertical(1); break;
      case "ArrowUp": vertical(-1); break;
      case "ArrowRight": if (active < 0) return; setActive(Math.min(active + 1, options.length - 1)); break;
      case "ArrowLeft": if (active < 0) return; setActive(Math.max(active - 1, 0)); break;
      case "PageDown": setActive(Math.min(Math.max(active, 0) + cols() * 4, options.length - 1)); break;
      case "PageUp": setActive(Math.max(active - cols() * 4, 0)); break;
      case "Enter": {
        // Enter here picks; it must never submit the card form.
        const o = options[active] ?? (search.value.trim() ? options[0] : null);
        if (!o) break;
        choose(o.dataset.e);
        closePanel({ focusSlot: true });
        break;
      }
      case "Escape": closePanel({ focusSlot: true }); break;
      default: return;
    }
    ev.preventDefault();
    ev.stopPropagation(); // Escape closes the picker, not the whole sheet
  });
  grid.addEventListener("click", (ev) => {
    const o = ev.target.closest("[role=option]");
    if (!o) return;
    choose(o.dataset.e);
    buzz(8);
    closePanel();
    if (!coarse) title.focus();
  });
  groupsEl.addEventListener("click", (ev) => {
    const b = ev.target.closest("[data-target]");
    const sec = b && grid.querySelector(`#${b.dataset.target}`);
    if (sec) grid.scrollTo({ top: sec.offsetTop - grid.offsetTop, behavior: "smooth" });
  });
  grid.addEventListener("scroll", () => {
    const secs = [...grid.querySelectorAll("section[id]")];
    const top = grid.scrollTop + grid.offsetTop + 8;
    const current = secs.filter((s) => s.offsetTop <= top).pop() ?? secs[0];
    groupsEl.querySelectorAll("[data-target]").forEach((b) => b.setAttribute("aria-current", b.dataset.target === current?.id));
  }, { passive: true });

  // ── Tint ────────────────────────────────────────────────────────────────
  function setHue(h, { quiet = false, detent = false } = {}) {
    let next = ((Math.round(h) % 360) + 360) % 360;
    if (detent && (next < 10 || next > 350)) next = 0; // a soft detent at the original colour while sliding
    if (!quiet && next !== hue) {
      if (next === 0 || Math.floor(next / 30) !== Math.floor(hue / 30)) buzz(next === 0 ? 14 : 4);
    }
    hue = next;
    hueInput.value = String(hue);
    tintRange.value = String(hue);
    tintRange.setAttribute("aria-valuetext", hue ? `Shifted ${hue} degrees` : "Original colour");
    tintLabel.textContent = hue ? `Shifted ${hue}°` : "Original colour";
    if (!quiet) show();
    else for (const el of [preview, tintPreview]) el.style.setProperty("--hue", `${hue}deg`);
  }

  function renderStrip(e) {
    if (tintStrip.dataset.e === e) return;
    tintStrip.dataset.e = e;
    tintStrip.replaceChildren(...Array.from({ length: 8 }, (_, i) => {
      const s = document.createElement("span");
      s.className = "emoji grid w-[2.3rem] place-items-center text-2xl leading-none";
      s.style.setProperty("--hue", `${Math.round((i / 7) * 359)}deg`);
      s.textContent = e;
      return s;
    }));
  }

  function openTint() {
    if (!tint.hidden || root.dataset.tint === "off") return;
    tint.hidden = false;
    show();
    store.set("hantera.tinted", true);
    tintTip.hidden = true;
  }
  function closeTint({ focusSlot = false } = {}) {
    tint.hidden = true;
    if (focusSlot) slot.focus();
  }
  tintRange.addEventListener("input", () => setHue(Number(tintRange.value)));
  tintRange.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" || ev.key === "Enter") { ev.preventDefault(); ev.stopPropagation(); closeTint({ focusSlot: true }); }
  });
  $("[data-tint-reset]").addEventListener("click", () => setHue(0));
  document.addEventListener("pointerdown", (ev) => {
    if (!tint.hidden && !tint.contains(ev.target) && !slot.contains(ev.target)) closeTint();
  });

  // Pointer: tap = picker; hold = tint; hold-and-slide = scrub the hue, release to keep it.
  const HOLD_MS = 380;
  let press = null;
  slot.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0) return;
    press = { x: ev.clientX, y: ev.clientY, id: ev.pointerId, held: false, moved: false, base: hue };
    press.timer = setTimeout(() => {
      press.held = true;
      slot.setPointerCapture(press.id);
      slot.setAttribute("data-holding", "");
      buzz(15);
      openTint();
    }, HOLD_MS);
  });
  slot.addEventListener("pointermove", (ev) => {
    if (!press) return;
    const dx = ev.clientX - press.x;
    if (!press.held) {
      if (Math.hypot(dx, ev.clientY - press.y) > 10) { clearTimeout(press.timer); press = null; }
      return;
    }
    if (Math.abs(dx) > 4) press.moved = true;
    // A full sweep of the slider's width is a full turn of the hue wheel.
    setHue(press.base + (dx / tintRange.clientWidth) * 360, { detent: true });
  });
  const release = () => {
    if (!press) return;
    clearTimeout(press.timer);
    slot.removeAttribute("data-holding");
    if (press.held) {
      slot.dataset.swallowClick = "1";
      if (press.moved) setTimeout(() => closeTint(), 500); // a slide is a complete gesture
      else tintRange.focus({ preventScroll: true });
    }
    press = null;
  };
  slot.addEventListener("pointerup", release);
  slot.addEventListener("pointercancel", release);
  slot.addEventListener("contextmenu", (ev) => { ev.preventDefault(); openTint(); tintRange.focus(); });

  // Keyboard: a tap of Enter/Space opens the picker; holding the key opens the tint slider.
  let keyHeld = false;
  let keyStarted = false; // the key went down on the slot (not, say, Enter in search that moved focus here)
  slot.addEventListener("keydown", (ev) => {
    if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      if (!ev.repeat) keyStarted = true;
      if (ev.repeat && !keyHeld) { keyHeld = true; openTint(); tintRange.focus(); buzz(15); }
      return;
    }
    // Start typing on the slot to search; Escape closes whatever is open.
    if (ev.key === "Escape" && (!panel.hidden || !tint.hidden)) {
      ev.preventDefault(); ev.stopPropagation(); closePanel(); closeTint();
      return;
    }
    if (ev.key.length === 1 && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      ev.preventDefault();
      openPanel(ev.key);
    }
  });
  slot.addEventListener("keyup", (ev) => {
    if (ev.key !== "Enter" && ev.key !== " ") return;
    const started = keyStarted;
    keyStarted = false;
    if (keyHeld) { keyHeld = false; return; }
    if (started) togglePanel();
  });
  slot.addEventListener("click", (ev) => {
    if (ev.detail === 0) return; // keyboard "clicks" are handled on keyup above
    if (slot.dataset.swallowClick) { delete slot.dataset.swallowClick; return; }
    togglePanel();
  });
  slot.addEventListener("paste", (ev) => {
    const e = firstEmoji(ev.clipboardData?.getData("text") ?? "");
    if (e) { ev.preventDefault(); load().then(() => choose(e)); }
  });

  // A "new" sheet starts fresh every time it opens; an edit sheet keeps what it was given.
  if (root.dataset.reset !== "false") root.closest("dialog")?.addEventListener("close", () => {
    chosen = null; picked = false;
    setHue(0, { quiet: true });
    closePanel(); closeTint();
    suggestEl.replaceChildren();
    show();
  });

  setHue(hue, { quiet: true });
  show();
  }

  const initAll = (scope) => scope.querySelectorAll?.("[data-emoji-picker]").forEach(init);
  initAll(document);
  document.addEventListener("htmx:load", (e) => initAll(e.detail.elt));
})();
