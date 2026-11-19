// Generic overlays: toasts, context menu, modal dialogs, popovers.
import { el, icon } from "./util.js";

const $ = (id) => document.getElementById(id);

// ---------- toasts ----------
export function toast({ kind = "ok", title, sub, list, actions = [], timeout = 7000 }) {
  const host = $("toasts");
  const body = el("div", { class: "toast-body" },
    el("p", { class: "t-title", text: title }),
    sub ? el("p", { class: "t-sub", text: sub }) : null);
  if (list && list.length) body.append(el("ul", null, ...list.map((t) => el("li", { text: t }))));
  const acts = el("div", { class: "toast-acts" });
  const ic = icon(kind === "err" ? "errCircle" : kind === "warn" ? "warn" : "okCircle", "ic toast-ic");
  const node = el("div", { class: `toast ${kind}`, role: kind === "err" ? "alert" : "status" }, ic, body, acts);
  const close = () => { node.remove(); clearTimeout(timer); };
  for (const a of actions) {
    acts.append(el("button", { class: "btn btn-sm", type: "button", text: a.label, onclick: () => { close(); a.run(); } }));
  }
  const x = el("button", { class: "icon-btn", type: "button", "aria-label": "Dismiss", onclick: close });
  x.append(icon("close", "ic-sm"));
  acts.append(x);
  host.append(node);
  while (host.children.length > 4) host.firstElementChild.remove();
  let timer = timeout ? setTimeout(close, timeout) : null;
  node.addEventListener("mouseenter", () => clearTimeout(timer));
  node.addEventListener("mouseleave", () => { if (timeout) timer = setTimeout(close, timeout); });
  return close;
}
export const toastError = (title, message) => toast({ kind: "err", title, sub: message, timeout: 10000 });

// ---------- context menu ----------
let menuClose = null;
export function openMenu(x, y, items) {
  closeMenu();
  const m = $("menu");
  m.replaceChildren();
  for (const it of items) {
    if (it === "-") { m.append(el("hr")); continue; }
    const b = el("button", { type: "button", role: "menuitem", class: it.danger ? "danger" : null });
    b.append(icon(it.icon, "ic-sm"), document.createTextNode(it.label));
    b.addEventListener("click", () => { closeMenu(); it.run(); });
    m.append(b);
  }
  m.hidden = false;
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.min(x, innerWidth - r.width - 8)}px`;
  m.style.top = `${Math.min(y, innerHeight - r.height - 8)}px`;
  const prevFocus = document.activeElement;
  m.querySelector("button")?.focus();
  const onDown = (e) => { if (!m.contains(e.target)) closeMenu(); };
  const onKey = (e) => {
    const btns = [...m.querySelectorAll("button")];
    const i = btns.indexOf(document.activeElement);
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMenu(); prevFocus?.focus?.(); }
    else if (e.key === "ArrowDown") { e.preventDefault(); btns[(i + 1) % btns.length].focus(); }
    else if (e.key === "ArrowUp") { e.preventDefault(); btns[(i - 1 + btns.length) % btns.length].focus(); }
    else if (e.key === "Tab") { e.preventDefault(); }
  };
  setTimeout(() => document.addEventListener("pointerdown", onDown, true));
  document.addEventListener("keydown", onKey, true);
  window.addEventListener("blur", closeMenu, { once: true });
  menuClose = () => {
    document.removeEventListener("pointerdown", onDown, true);
    document.removeEventListener("keydown", onKey, true);
    m.hidden = true;
  };
}
export function closeMenu() { if (menuClose) { const c = menuClose; menuClose = null; c(); } }
export const menuOpen = () => !!menuClose;

// ---------- modal dialogs ----------
const stack = [];
export function openDialog({ content, wide = false, label, onClose }) {
  const host = $("dialogHost");
  const d = el("div", { class: `dialog${wide ? " wide" : ""}`, role: "dialog", "aria-modal": "true", "aria-label": label });
  d.append(content);
  host.append(d);
  $("scrim").hidden = false;
  const prevFocus = document.activeElement;
  const entry = {
    node: d,
    close: (result) => {
      d.remove();
      stack.splice(stack.indexOf(entry), 1);
      if (!stack.length) $("scrim").hidden = true;
      prevFocus?.focus?.({ preventScroll: true });
      onClose?.(result);
    },
  };
  stack.push(entry);
  d.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); entry.close(null); return; }
    if (e.key === "Tab") { // keep focus inside
      const f = [...d.querySelectorAll("button, input, select, [tabindex]:not([tabindex='-1'])")].filter((n) => !n.disabled && n.offsetParent);
      if (!f.length) return;
      const i = f.indexOf(document.activeElement);
      if (e.shiftKey && i <= 0) { e.preventDefault(); f[f.length - 1].focus(); }
      else if (!e.shiftKey && i === f.length - 1) { e.preventDefault(); f[0].focus(); }
    }
    e.stopPropagation();
  });
  requestAnimationFrame(() => (d.querySelector("[data-autofocus]") || d.querySelector("button, input"))?.focus());
  return entry;
}
export const dialogOpen = () => stack.length > 0;

// Simple confirm. Resolves true/false.
export function confirmDialog({ title, body, okLabel, okClass = "btn-primary", extra }) {
  return new Promise((resolve) => {
    const ok = el("button", { class: `btn ${okClass}`, type: "button", text: okLabel });
    const cancel = el("button", { class: "btn", type: "button", text: "Cancel", "data-autofocus": true });
    const content = el("div", null,
      el("div", { class: "dialog-body" }, el("h2", { text: title }), ...body, extra?.node || null),
      el("div", { class: "dialog-foot" }, cancel, ok));
    if (extra) extra.bind(ok);
    const dlg = openDialog({ content, label: title, onClose: (r) => resolve(!!r) });
    ok.addEventListener("click", () => dlg.close(true));
    cancel.addEventListener("click", () => dlg.close(false));
  });
}

// ---------- popover ----------
export function openPopover(pop, anchor, onClose) {
  pop.hidden = false;
  const a = anchor.getBoundingClientRect();
  const r = pop.getBoundingClientRect();
  pop.style.left = `${Math.max(8, Math.min(a.left, innerWidth - r.width - 8))}px`;
  pop.style.top = `${Math.min(a.bottom + 6, innerHeight - r.height - 8)}px`;
  const onDown = (e) => { if (!pop.contains(e.target) && !anchor.contains(e.target)) close(); };
  const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); anchor.focus(); } };
  setTimeout(() => document.addEventListener("pointerdown", onDown, true));
  document.addEventListener("keydown", onKey, true);
  function close() {
    pop.hidden = true;
    document.removeEventListener("pointerdown", onDown, true);
    document.removeEventListener("keydown", onKey, true);
    onClose?.();
  }
  return close;
}
