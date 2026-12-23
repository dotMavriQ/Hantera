// Hantera: the few behaviours HTML can't express on its own.
// Strict CSP: no inline scripts, no eval. Everything here hangs off data- attributes.
(() => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const csrf = () => $('meta[name="csrf-token"]')?.content ?? "";
  const sheet = () => document.getElementById("new-card");

  // ── Every request carries the session's CSRF token ─────────────────────
  document.addEventListener("htmx:configRequest", (e) => {
    const token = csrf();
    if (token) e.detail.headers["X-CSRF-Token"] = token;
  });
  const post = (url, body) => fetch(url, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf() },
    body: JSON.stringify(body),
  });

  // ── Toasts ─────────────────────────────────────────────────────────────
  let toastTimer = null;
  const toast = (text, tone = "info") => {
    const el = document.getElementById("toast");
    if (!el || !text) return;
    el.textContent = text;
    el.dataset.tone = tone;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (el.hidden = true), tone === "error" ? 5000 : 3000);
  };
  window.hanteraToast = toast;
  // The server's plain-text error bodies are written for people: show them.
  document.addEventListener("htmx:responseError", (e) => {
    const xhr = e.detail.xhr;
    if (xhr.status === 401) return; // hx-redirect to sign-in handles it
    const text = (xhr.responseText || "").trim();
    const fallback = xhr.status === 429 ? "Slow down a moment, then try again." : "That didn't work. Try again.";
    toast(text && text.length < 200 && !text.startsWith("<") ? text : fallback, "error");
  });
  document.addEventListener("htmx:sendError", () => toast("Couldn't reach Hantera. Check your connection.", "error"));
  document.addEventListener("htmx:timeout", () => toast("That took too long. Try again.", "error"));
  // `HX-Trigger: {"toast": "..."}` from the server.
  document.addEventListener("toast", (e) => toast(e.detail?.value ?? e.detail));

  // ── Online / offline ───────────────────────────────────────────────────
  const net = () => { const b = document.getElementById("net"); if (b) b.hidden = navigator.onLine; };
  addEventListener("online", () => { net(); toast("Back online."); });
  addEventListener("offline", net);
  document.addEventListener("DOMContentLoaded", net);

  // ── Sheets and dialogs ─────────────────────────────────────────────────
  document.addEventListener("click", (e) => {
    if (e.target.closest("[data-open-sheet]")) sheet()?.showModal();
    // Tapping the dimmed backdrop closes a sheet: that click lands on the <dialog> itself.
    if (e.target.matches?.("dialog.sheet[open]")) e.target.close();
  });

  // A task's quick-pick chips fill in the date field, and picking a date clears the chips.
  document.addEventListener("change", (e) => {
    const form = e.target.closest(".card-form");
    if (!form) return;
    if (e.target.name === "due_in") {
      const due = form.querySelector("[name=due_on]");
      if (e.target.value === "") { due.value = ""; due.dispatchEvent(new Event("input", { bubbles: true })); return; }
      const d = new Date();
      if (d.getHours() < 6) d.setDate(d.getDate() - 1);
      d.setDate(d.getDate() + Number(e.target.value));
      due.value = d.toLocaleDateString("sv-SE");
      // Tell the sheet's sentence the date changed.
      due.dispatchEvent(new Event("input", { bubbles: true }));
    }
    if (e.target.name === "due_on") form.querySelectorAll("[name=due_in]").forEach((r) => (r.checked = false));
  });

  // Several times a day can't share one set time: the sheet hides it (app.css, data-many).
  // A one-off gets a time only once it has a date (data-dated).
  const many = (form) => {
    if (!form) return;
    form.toggleAttribute("data-many", Number(form.querySelector("[name=per_day]")?.value) > 1);
    form.toggleAttribute("data-dated", !!form.querySelector("[name=due_on]")?.value);
  };
  document.addEventListener("input", (e) => { if (["per_day", "due_on"].includes(e.target.name)) many(e.target.closest(".card-form")); });
  document.addEventListener("change", (e) => { if (["due_in", "due_on"].includes(e.target.name)) many(e.target.closest(".card-form")); });
  document.addEventListener("htmx:load", (e) => e.detail.elt.querySelectorAll?.(".card-form").forEach(many));
  document.querySelectorAll(".card-form").forEach(many);

  // ── "Are you sure?" in Hantera's own dialog, not the browser's ─────────
  // A native confirm() blocks the page and looks like a phishing prompt in an installed app.
  const ask = (text) => new Promise((resolve) => {
    const d = document.getElementById("confirm");
    if (!d) return resolve(window.confirm(text));
    d.querySelector("#confirm-text").textContent = text;
    const done = (yes) => { d.close(); resolve(yes); };
    d.querySelector("[data-confirm-yes]").onclick = () => done(true);
    d.querySelector("[data-confirm-no]").onclick = () => done(false);
    d.oncancel = () => resolve(false);
    d.showModal();
    d.querySelector("[data-confirm-no]").focus();
  });
  document.addEventListener("submit", (e) => {
    const form = e.target;
    const msg = form.dataset.confirm;
    if (!msg) return;
    if (form.dataset.confirmed) { delete form.dataset.confirmed; return; }
    // Capture phase, so this runs before htmx or boost see the submit.
    e.preventDefault();
    e.stopImmediatePropagation();
    ask(msg).then((yes) => { if (yes) { form.dataset.confirmed = "1"; form.requestSubmit(); } });
  }, true);

  // A small buzz when something gets checked, where the device supports it.
  document.addEventListener("htmx:beforeRequest", (e) => {
    if (e.detail.elt.matches?.(".check, .state-btn") && navigator.vibrate) navigator.vibrate(12);
  });

  // /#new opens straight into the sheet (the home-screen "New card" shortcut uses it).
  const openFromHash = () => { if (location.hash === "#new") { history.replaceState(null, "", location.pathname); sheet()?.showModal(); } };
  document.addEventListener("DOMContentLoaded", openFromHash);
  addEventListener("hashchange", openFromHash);

  // ── Habits: count taps on the device, send them together ───────────────
  // Fast tapping used to fire one request per tap, and a slow reply could redraw the card
  // between taps and eat one. Now each tap counts at once on screen; after a short pause
  // the total goes in one request. The server caps it, so the count can't run away.
  const pending = new Map(); // card id → { n, timer, busy }
  const flush = (id) => {
    const p = pending.get(id);
    if (!p || p.busy || p.n === 0) return;
    const times = p.n;
    p.n = 0;
    p.busy = true;
    htmx.ajax("POST", `/cards/${id}/check`, { target: `#card-${id}`, swap: "outerHTML", values: { times } })
      .finally(() => {
        p.busy = false;
        if (p.n > 0) flush(id); else pending.delete(id);
      });
  };
  document.addEventListener("click", (e) => {
    const btn = e.target.closest?.("[data-habit]");
    if (!btn || btn.disabled) return;
    e.preventDefault();
    const id = btn.dataset.habit;
    const p = pending.get(id) ?? { n: 0, timer: null, busy: false };
    pending.set(id, p);
    const shown = Number(btn.dataset.count) + 1;
    const cap = btn.dataset.cap ? Number(btn.dataset.cap) : Infinity;
    if (shown > cap) return;
    btn.dataset.count = String(shown);
    p.n += 1;
    const count = btn.querySelector("[data-habit-count]");
    if (count) { count.hidden = false; count.textContent = String(shown); }
    btn.querySelector("svg:not(:only-child)")?.remove();
    btn.setAttribute("data-pending", "");
    btn.setAttribute("aria-label", `Counted ${shown}`);
    if (navigator.vibrate) navigator.vibrate(10);
    if (shown >= cap) btn.disabled = true;
    clearTimeout(p.timer);
    p.timer = setTimeout(() => flush(id), 700);
  });
  // Leaving the page with taps still waiting: send them anyway.
  addEventListener("pagehide", () => {
    for (const [id, p] of pending) {
      if (p.n > 0) {
        const body = new URLSearchParams({ times: String(p.n), _token: csrf() });
        navigator.sendBeacon(`/cards/${id}/check`, body);
      }
    }
  });

  // ── Polling that never fights the person using the page ────────────────
  // A list refreshes every few seconds, but not while you're holding a button, typing,
  // in a sheet, or while one of your own changes is on its way.
  let inFlight = 0;
  document.addEventListener("htmx:beforeRequest", (e) => {
    const elt = e.detail.elt;
    if (elt.matches?.("[data-poll]")) {
      const busy = document.hidden || inFlight > 0 || press || document.querySelector("[data-pressing], dialog[open], [popover]:popover-open")
        || document.activeElement?.matches?.("input, textarea, select");
      if (busy) { e.preventDefault(); return; }
    } else {
      inFlight += 1;
    }
  });
  document.addEventListener("htmx:afterRequest", (e) => {
    if (!e.detail.elt.matches?.("[data-poll]")) inFlight = Math.max(0, inFlight - 1);
  });

  // ── Press and hold ──────────────────────────────────────────────────────
  // `data-hold-url` (+ `data-hold-vals`) posts on a long press instead of the tap action;
  // `data-hold-open` opens that popover. Right-click and holding Enter/Space do the same,
  // so the gesture is never the only way in.
  const HOLD_MS = 450;
  let press = null;
  const holdable = (el) => el?.closest?.("[data-hold-url], [data-hold-open]");
  const fireHold = (el) => {
    el.dataset.held = "1";
    el.removeAttribute("data-pressing");
    if (navigator.vibrate) navigator.vibrate(18);
    if (el.dataset.holdOpen) {
      // A manual popover: a native light-dismiss would close it on the very release that ends the hold.
      const pop = document.getElementById(el.dataset.holdOpen);
      pop?.showPopover();
      pop?.querySelector("button")?.focus({ preventScroll: true });
    } else {
      // No `source`: htmx would merge the element's own hx-vals (the tap's values) over these.
      htmx.ajax("POST", el.dataset.holdUrl, {
        target: el.getAttribute("hx-target") || el,
        swap: el.getAttribute("hx-swap") || "outerHTML",
        values: JSON.parse(el.dataset.holdVals || "{}"),
      });
    }
  };
  document.addEventListener("pointerdown", (e) => {
    const el = holdable(e.target);
    if (!el || e.button !== 0) return;
    delete el.dataset.held;
    el.setAttribute("data-pressing", "");
    press = { el, x: e.clientX, y: e.clientY, timer: setTimeout(() => fireHold(el), HOLD_MS) };
  });
  const cancelPress = () => {
    if (!press) return;
    clearTimeout(press.timer);
    press.el.removeAttribute("data-pressing");
    press = null;
  };
  document.addEventListener("pointermove", (e) => {
    if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) cancelPress();
  });
  document.addEventListener("pointerup", cancelPress);
  document.addEventListener("pointercancel", cancelPress);
  // The click that ends a long press is not a tap.
  document.addEventListener("click", (e) => {
    const el = holdable(e.target);
    if (el?.dataset.held) { e.preventDefault(); e.stopPropagation(); delete el.dataset.held; }
  }, true);
  document.addEventListener("contextmenu", (e) => {
    const el = holdable(e.target);
    if (el) { e.preventDefault(); fireHold(el); delete el.dataset.held; }
  });
  document.addEventListener("pointerdown", (e) => {
    document.querySelectorAll("[popover=manual]:popover-open").forEach((p) => {
      // The button that toggles it handles its own taps.
      if (!p.contains(e.target) && !e.target.closest?.(`[popovertarget="${p.id}"]`)) p.hidePopover();
    });
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") document.querySelectorAll("[popover=manual]:popover-open").forEach((p) => p.hidePopover());
  });

  let keyStart = null;
  document.addEventListener("keydown", (e) => {
    const el = holdable(e.target);
    if (!el || (e.key !== "Enter" && e.key !== " ")) return;
    e.preventDefault();
    if (!e.repeat) keyStart = el;
    else if (!el.dataset.held) fireHold(el);
  });
  document.addEventListener("keyup", (e) => {
    const el = holdable(e.target);
    if (!el || (e.key !== "Enter" && e.key !== " ")) return;
    const started = keyStart === el;
    keyStart = null;
    if (el.dataset.held) { delete el.dataset.held; return; }
    if (started) el.click();
  });

  // ── Arranging Today ─────────────────────────────────────────────────────
  // Drag a card within its section (hold briefly first on touch, so scrolling still works),
  // or Alt+↑/↓ on a card. Either way the section switches to your own order.
  const saveOrder = (list, focusId) => {
    const ids = [...list.querySelectorAll(":scope > li[data-id]")].map((li) => li.dataset.id);
    htmx.ajax("POST", "/cards/order", {
      target: "#today",
      swap: "outerHTML",
      values: { kind: list.dataset.sortable, ids },
    }).then(() => {
      if (focusId) document.querySelector(`li[data-id="${focusId}"] button`)?.focus();
    });
  };
  const initSortables = (scope) => {
    scope.querySelectorAll?.("[data-sortable]").forEach((list) => {
      if (list.dataset.sortReady || !window.Sortable) return;
      list.dataset.sortReady = "1";
      Sortable.create(list, {
        draggable: "li[data-id]",
        dataIdAttr: "data-id",
        animation: 180,
        // Sortable's own pointer-driven drag, the same on touch and mouse (native DnD is flaky on phones).
        forceFallback: true,
        fallbackTolerance: 4,
        fallbackOnBody: true,
        delay: 220,
        delayOnTouchOnly: true,
        touchStartThreshold: 6,
        ghostClass: "drag-ghost",
        chosenClass: "drag-chosen",
        onChoose: () => navigator.vibrate && navigator.vibrate(10),
        onEnd: (e) => { if (e.oldIndex !== e.newIndex) saveOrder(list); },
      });
    });
  };
  document.addEventListener("DOMContentLoaded", () => initSortables(document));
  document.addEventListener("htmx:load", (e) => initSortables(e.detail.elt));
  document.addEventListener("keydown", (e) => {
    if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    const li = e.target.closest?.("[data-sortable] > li[data-id]");
    if (!li) return;
    e.preventDefault();
    const other = e.key === "ArrowUp" ? li.previousElementSibling : li.nextElementSibling;
    if (!other?.dataset.id) return;
    e.key === "ArrowUp" ? other.before(li) : other.after(li);
    const name = li.querySelector(".font-semibold")?.textContent.trim() ?? "Card";
    document.getElementById("announce").textContent = `${name} moved ${e.key === "ArrowUp" ? "up" : "down"}`;
    saveOrder(li.parentElement, li.dataset.id);
  });

  // ── Lists ───────────────────────────────────────────────────────────────
  // A new item gets an emoji from its name ("milk" → 🥛), and a pasted link becomes a wish.
  document.addEventListener("htmx:configRequest", (e) => {
    if (!e.detail.elt.matches?.("[data-add-item]")) return;
    const p = e.detail.parameters;
    const raw = String(p.get?.("title") ?? p.title ?? "").trim();
    const set = (k, v) => (p.set ? p.set(k, v) : (p[k] = v));
    if (/^https?:\/\/\S+$/i.test(raw)) {
      set("link", raw);
      try { set("title", new URL(raw).hostname.replace(/^www\./, "")); } catch {}
    } else if (window.hanteraEmoji) {
      const [e1] = window.hanteraEmoji.suggest(raw.replace(/^\d+\s*[x×]?\s+/, ""), 1);
      if (e1) set("emoji", e1);
    }
  });
  document.addEventListener("htmx:afterRequest", (e) => {
    const form = e.detail.elt;
    if (form.matches?.("[data-add-item]") && e.detail.successful) {
      form.reset();
      form.querySelector("[name=title]").focus();
    }
    if (form.closest?.("dialog[data-close-on-save]") && e.detail.successful && form.tagName === "FORM") {
      form.closest("dialog").close();
    }
  });
  // The item sheet arrives over htmx; open it once it's in.
  document.addEventListener("htmx:afterSwap", (e) => {
    const t = e.detail.target;
    if (t.tagName === "DIALOG" && !t.open) t.showModal();
  });
  document.addEventListener("click", (e) => {
    const opener = e.target.closest("[data-open-dialog]");
    if (opener) document.getElementById(opener.dataset.openDialog)?.showModal();
    const closer = e.target.closest("[data-close-dialog]");
    if (closer) closer.closest("dialog")?.close();
  });
  window.hanteraEmoji?.load();

  // ── Readouts on charts ──────────────────────────────────────────────────
  // Anything with data-tip shows it on hover, or on tap for touch screens.
  let tip = null;
  const showTip = (el) => {
    tip ??= Object.assign(document.body.appendChild(document.createElement("div")), { id: "tip", role: "status" });
    tip.textContent = el.dataset.tip;
    tip.hidden = false;
    const r = el.getBoundingClientRect(), t = tip.getBoundingClientRect();
    const left = Math.min(Math.max(8, r.left + r.width / 2 - t.width / 2), innerWidth - t.width - 8);
    const top = r.top - t.height - 8 < 8 ? r.bottom + 8 : r.top - t.height - 8;
    tip.style.left = `${left}px`;
    tip.style.top = `${top}px`;
  };
  const hideTip = () => { if (tip) tip.hidden = true; };
  document.addEventListener("pointerover", (e) => {
    const el = e.target.closest?.("[data-tip]");
    if (el && e.pointerType === "mouse") showTip(el);
  });
  document.addEventListener("pointerout", (e) => { if (e.pointerType === "mouse" && e.target.closest?.("[data-tip]")) hideTip(); });
  document.addEventListener("click", (e) => {
    const el = e.target.closest?.("[data-tip]");
    el ? showTip(el) : hideTip();
  });
  addEventListener("scroll", hideTip, { passive: true, capture: true });
  // Long timelines start at today, on the right.
  const scrollToEnd = (scope) => scope.querySelectorAll?.("[data-scroll-end]").forEach((el) => (el.scrollLeft = el.scrollWidth));
  document.addEventListener("DOMContentLoaded", () => scrollToEnd(document));
  document.addEventListener("htmx:load", (e) => scrollToEnd(e.detail.elt));

  // ── Tasks with subtasks ─────────────────────────────────────────────────
  // The locked circle says no: a shake, a double buzz, how many are left, and the list opens.
  document.addEventListener("click", (e) => {
    const b = e.target.closest?.("[data-blocked]");
    if (!b) return;
    e.preventDefault();
    b.classList.remove("nope");
    void b.offsetWidth; // restart the animation
    b.classList.add("nope");
    if (navigator.vibrate) navigator.vibrate([12, 60, 12]);
    b.dataset.tip = b.dataset.blocked;
    showTip(b);
    setTimeout(hideTip, 1600);
    const list = document.getElementById(b.getAttribute("aria-controls"));
    if (list) list.open = true;
  });
  // Ticking or adding a subtask redraws Today: keep open checklists open, and keep typing
  // in "Add a step" if that's where you were.
  let openLists = [];
  let typingIn = null;
  document.addEventListener("htmx:beforeSwap", () => {
    openLists = [...document.querySelectorAll("details[data-keep-open][open]")].map((d) => d.id);
    typingIn = document.activeElement?.dataset?.stepQuickInput ?? null;
  });
  document.addEventListener("htmx:afterSwap", () => {
    openLists.forEach((id) => { const d = document.getElementById(id); if (d) d.open = true; });
    if (typingIn) document.querySelector(`[data-step-quick-input="${typingIn}"]`)?.focus();
  });

  // ── The subtask editor in a task's sheet ────────────────────────────────
  const stepBox = (el) => el.closest?.("[data-steps]");
  const addStep = (box, title = "", after = null) => {
    const li = box.querySelector("[data-step-template]").content.firstElementChild.cloneNode(true);
    li.querySelector("[name=sub_title]").value = title;
    after ? after.after(li) : box.querySelector("[data-step-list]").append(li);
    return li;
  };
  const stepInput = (li) => li?.querySelector("[name=sub_title]");
  const focusEnd = (input) => { input.focus(); input.setSelectionRange(input.value.length, input.value.length); };
  const addLines = (box, text) => text.split(/\r?\n/).map((l) => l.replace(/^\s*[-*•]\s*/, "").trim()).filter(Boolean).forEach((l) => addStep(box, l));

  document.addEventListener("keydown", (e) => {
    const box = stepBox(e.target);
    if (!box) return;
    if (e.target.matches("[data-step-add]")) {
      if (e.key === "Enter") {
        e.preventDefault(); // add the subtask, don't submit the card
        addLines(box, e.target.value);
        e.target.value = "";
      } else if (e.key === "ArrowUp") {
        const last = box.querySelector("[data-step-list] > li:last-child");
        if (last) { e.preventDefault(); focusEnd(stepInput(last)); }
      }
      return;
    }
    const row = e.target.closest("[data-step]");
    if (!row || e.target.name !== "sub_title") return;
    const prev = row.previousElementSibling, next = row.nextElementSibling;
    if (e.key === "Enter") {
      e.preventDefault();
      stepInput(addStep(box, "", row)).focus();
    } else if (e.key === "Backspace" && e.target.value === "") {
      e.preventDefault();
      row.remove();
      prev ? focusEnd(stepInput(prev)) : box.querySelector("[data-step-add]").focus();
    } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      if (e.key === "ArrowUp" && prev) prev.before(row);
      if (e.key === "ArrowDown" && next) next.after(row);
      e.target.focus();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      next ? focusEnd(stepInput(next)) : box.querySelector("[data-step-add]").focus();
    } else if (e.key === "ArrowUp" && prev) {
      e.preventDefault();
      focusEnd(stepInput(prev));
    }
  });
  // Pasting a list into "Add a subtask" makes one row per line.
  document.addEventListener("paste", (e) => {
    if (!e.target.matches?.("[data-step-add]")) return;
    const text = e.clipboardData?.getData("text") ?? "";
    if (!text.includes("\n")) return;
    e.preventDefault();
    addLines(stepBox(e.target), text);
  });
  document.addEventListener("click", (e) => {
    const remove = e.target.closest?.("[data-step-remove]");
    if (!remove) return;
    const row = remove.closest("[data-step]"), box = stepBox(row);
    const goTo = stepInput(row.nextElementSibling) ?? stepInput(row.previousElementSibling) ?? box.querySelector("[data-step-add]");
    row.remove();
    goTo.focus();
  });
  // Typing in "Add a subtask" and then saving without pressing Enter still keeps it.
  document.addEventListener("submit", (e) => {
    e.target.querySelectorAll?.("[data-steps]").forEach((box) => {
      const add = box.querySelector("[data-step-add]");
      if (add.value.trim()) { addLines(box, add.value); add.value = ""; }
    });
  }, true);
  const initStepSort = (scope) => scope.querySelectorAll?.("[data-step-list]").forEach((list) => {
    if (list.dataset.sortReady || !window.Sortable) return;
    list.dataset.sortReady = "1";
    Sortable.create(list, { handle: "[data-step-handle]", animation: 150, forceFallback: true, fallbackOnBody: true, ghostClass: "drag-ghost" });
  });
  document.addEventListener("DOMContentLoaded", () => initStepSort(document));
  document.addEventListener("htmx:load", (e) => initStepSort(e.detail.elt));
  // After the new-card sheet is reset, its subtask rows go too.
  document.getElementById("new-card")?.addEventListener("close", (e) => e.target.querySelectorAll("[data-step-list] > li").forEach((li) => li.remove()));

  // ── Profile photo ───────────────────────────────────────────────────────
  // /team#photo (where a direct visit to the photo sheet lands) opens the sheet.
  document.addEventListener("DOMContentLoaded", () => {
    if (location.hash !== "#photo" || !document.getElementById("photo-sheet")) return;
    history.replaceState(null, "", location.pathname);
    htmx.ajax("GET", "/me/photo", { target: "#photo-sheet", swap: "innerHTML" });
  });
  // Picking a file previews it in the circle; anything over the limit is caught before uploading.
  document.addEventListener("change", (e) => {
    const input = e.target.closest?.("[data-photo-input]");
    if (!input) return;
    const form = input.closest("[data-photo-form]");
    const file = input.files?.[0];
    const error = form.querySelector("[data-photo-error]");
    const save = form.querySelector("[data-photo-save]");
    const preview = form.querySelector("[data-photo-preview]");
    error.classList.add("hidden");
    if (!file) return;
    const max = Number(form.dataset.maxBytes);
    if (file.size > max || !file.type.startsWith("image/")) {
      error.textContent = file.size > max
        ? `That photo is ${(file.size / 1048576).toFixed(1)} MB; the limit is ${max / 1048576} MB.`
        : "That doesn't look like a photo.";
      error.classList.remove("hidden");
      input.value = "";
      save.disabled = true;
      return;
    }
    preview.src = URL.createObjectURL(file);
    preview.hidden = false;
    save.disabled = false;
    save.focus();
  });
  // Forms marked data-swap-errors show the server's answer even when it's a 4xx (validation).
  document.addEventListener("htmx:beforeSwap", (e) => {
    if (e.detail.requestConfig?.elt?.closest?.("[data-swap-errors]") && e.detail.xhr.status >= 400 && e.detail.xhr.status < 500) {
      e.detail.shouldSwap = true;
      e.detail.isError = false;
    }
  });
  // Uploading takes a moment on a phone: say so.
  document.addEventListener("htmx:beforeRequest", (e) => {
    const save = e.detail.elt.querySelector?.("[data-photo-save]");
    if (save) { save.disabled = true; save.textContent = "Saving…"; }
  });

  // Show / hide a password field.
  document.addEventListener("click", (e) => {
    const b = e.target.closest("[data-show-password]");
    if (!b) return;
    const input = b.parentElement.querySelector("[data-password]");
    const show = input.type === "password";
    input.type = show ? "text" : "password";
    b.textContent = show ? "Hide" : "Show";
    b.setAttribute("aria-pressed", String(show));
    input.focus();
  });


  // ── Notifications on this device ───────────────────────────────────────
  const pushBox = () => $("[data-push]");
  const b64 = (s) => {
    const pad = "=".repeat((4 - (s.length % 4)) % 4);
    const raw = atob((s + pad).replace(/-/g, "+").replace(/_/g, "/"));
    return Uint8Array.from(raw, (c) => c.charCodeAt(0));
  };
  const showPush = async () => {
    const box = pushBox();
    if (!box) return;
    const status = $("[data-push-status]", box), hint = $("[data-push-hint]", box);
    const on = $("[data-push-enable]", box), off = $("[data-push-disable]", box);
    const say = (text, help = "") => { status.textContent = text; hint.textContent = help; hint.hidden = !help; };
    on.hidden = off.hidden = true;
    const standalone = matchMedia("(display-mode: standalone)").matches || navigator.standalone;
    if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
      const ios = /iPhone|iPad/.test(navigator.userAgent);
      return say("This browser can't get notifications.", ios && !standalone
        ? "On iPhone and iPad: Share → Add to Home Screen, then open Hantera from there and turn them on."
        : "");
    }
    if (Notification.permission === "denied") {
      return say("Notifications are blocked for Hantera.", "Allow them in this browser's site settings, then come back here.");
    }
    try {
      const reg = await navigator.serviceWorker.ready;
      const sub = await reg.pushManager.getSubscription();
      if (sub) { say("On for this device."); off.hidden = false; }
      else { say("Off for this device."); on.hidden = false; }
    } catch {
      // Some browsers (private windows, no push service reachable) refuse even to look.
      say("This browser can't use notifications right now.", "Private windows and some privacy settings turn them off. Try a normal window, or the installed app.");
    }
  };
  document.addEventListener("click", async (e) => {
    if (e.target.closest("[data-push-enable]")) {
      try {
        const perm = await Notification.requestPermission();
        if (perm !== "granted") { toast("Notifications weren't allowed.", "error"); return showPush(); }
        const key = await fetch("/push/key", { credentials: "same-origin" }).then((r) => r.text());
        const reg = await navigator.serviceWorker.ready;
        const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64(key) });
        const res = await post("/push/subscribe", sub.toJSON());
        if (!res.ok) { await sub.unsubscribe(); toast((await res.text()) || "Couldn't turn them on.", "error"); }
        else { toast("Notifications on. Sending a test…"); htmx.ajax("POST", "/push/test", { swap: "none" }); setTimeout(() => location.reload(), 1500); }
      } catch (err) {
        toast("Couldn't turn notifications on here.", "error");
      }
      return showPush();
    }
    if (e.target.closest("[data-push-disable]")) {
      const reg = await navigator.serviceWorker.ready;
      const sub = await reg.pushManager.getSubscription();
      if (sub) { await post("/push/unsubscribe", { endpoint: sub.endpoint }); await sub.unsubscribe(); }
      toast("Notifications off for this device.");
      location.reload();
    }
  });
  // htmx:load fires for the whole body on a fresh load too, so that alone covers both
  // full page loads and boosted navigations.
  document.addEventListener("htmx:load", (e) => { if (e.detail.elt.querySelector?.("[data-push]") || e.detail.elt.matches?.("[data-push]")) showPush(); });

  // The time zone this device is in, next to the one Hantera uses.
  document.addEventListener("DOMContentLoaded", () => {
    const sel = $("[data-tz-select]"), hint = $("[data-tz-hint]");
    const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
    if (sel && hint && here && sel.value !== here) { hint.textContent = `This device is set to ${here}.`; hint.hidden = false; }
  });

  // ── The app shell ──────────────────────────────────────────────────────
  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
    // Signed out: forget the pages kept for offline use.
    if (location.pathname === "/login") navigator.serviceWorker.controller?.postMessage("signed-out");
  }
})();
