/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { el } from "./dom.js";
import { icon, menuIcon } from "./icons.js";
import type { MenuDestination } from "./menu-search.js";

interface SearchOptions {
  find(query: string): readonly MenuDestination[];
  href(entry: MenuDestination): string;
  choose(entry: MenuDestination): void;
}
let nextSearch = 0;

/** Forward the first printable key once when focus is on launcher chrome instead of an editor. */
export function typeIntoMenuSearch(event: KeyboardEvent, input: HTMLInputElement): void {
  const focused = input.ownerDocument.activeElement;
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.metaKey || event.ctrlKey ||
      event.altKey || event.key === " " || [...event.key].length !== 1 || input.disabled ||
      focused?.closest('input, textarea, select, [role="textbox"], [contenteditable]:not([contenteditable="false"])')) return;
  input.focus({ preventScroll: true });
  if (input.ownerDocument.activeElement !== input) return;
  event.preventDefault();
  const start = input.selectionStart ?? input.value.length, end = input.selectionEnd ?? start;
  if (input.maxLength >= 0 && input.value.length - (end - start) + event.key.length > input.maxLength) return;
  input.setRangeText(event.key, start, end, "end");
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

/** Shared inline and popover combobox. Native links retain middle-click and modified-click behavior. */
export function menuSearchResults(input: HTMLInputElement, options: SearchOptions, inline = false) {
  const results = el("div", undefined, inline ? "home-menu-results" : "office-menu-results");
  results.id = `menu-search-results-${++nextSearch}`; results.setAttribute("role", "listbox"); results.hidden = true;
  input.type = "search"; input.maxLength = 160; input.placeholder = "Search apps and menus…";
  input.setAttribute("aria-label", "Search apps and menus"); input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list"); input.setAttribute("aria-expanded", "false");
  input.setAttribute("aria-controls", results.id);
  let shown: readonly MenuDestination[] = [], active = -1;
  const close = (): void => {
    results.hidden = true; input.setAttribute("aria-expanded", "false"); input.removeAttribute("aria-activedescendant"); active = -1;
  };
  const select = (entry: MenuDestination): void => {
    if (!inline) { input.value = ""; input.focus(); close(); }
    options.choose(entry);
  };
  function highlight(index: number, scroll: boolean): void {
    results.children[active]?.setAttribute("aria-selected", "false");
    active = index;
    const option = results.children[active];
    if (option instanceof HTMLElement) {
      input.setAttribute("aria-activedescendant", option.id); option.setAttribute("aria-selected", "true");
      if (scroll) option.scrollIntoView?.({ block: "nearest" });
    } else input.removeAttribute("aria-activedescendant");
  }
  // Keep even very broad queries inexpensive. Scrolling and keyboard navigation expose the full set.
  const batchSize = 32;
  function appendUntil(count: number): void {
    const fragment = document.createDocumentFragment();
    for (let index = results.children.length; index < Math.min(count, shown.length); index++) {
      const entry = shown[index]!;
      const option = el("a", undefined, inline ? "home-menu-result" : "office-menu-option");
      option.href = options.href(entry);
      option.id = `${results.id}-${index}`; option.tabIndex = -1; option.dataset["menuId"] = String(entry.id);
      option.setAttribute("role", "option"); option.setAttribute("aria-selected", "false");
      option.setAttribute("aria-posinset", String(index + 1)); option.setAttribute("aria-setsize", String(shown.length));
      option.setAttribute("aria-label", entry.path);
      const artwork = menuIcon(entry.icon);
      artwork.setAttribute("aria-hidden", "true");
      const copy = el("span", undefined, "menu-result-copy");
      copy.append(el("span", entry.label, "menu-result-label"));
      if (entry.parentPath) copy.append(el("span", entry.parentPath, "menu-result-context"));
      option.append(artwork, copy);
      fragment.append(option);
    }
    results.append(fragment);
  }
  results.addEventListener("click", event => {
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    const option = event.target instanceof Element ? event.target.closest('[role="option"]') : null;
    if (option?.parentElement !== results) return;
    const entry = shown[Number(option.getAttribute("aria-posinset")) - 1];
    if (entry) { event.preventDefault(); select(entry); }
  });
  results.addEventListener("scroll", () => {
    if (!results.hidden && results.scrollTop + results.clientHeight >= results.scrollHeight - 96 &&
        results.children.length < shown.length) appendUntil(results.children.length + batchSize);
  }, { passive: true });
  const render = (): number => {
    if (input.disabled || inline && !input.value.trim()) { close(); return 0; }
    shown = options.find(input.value);
    active = -1;
    results.replaceChildren();
    appendUntil(batchSize);
    if (!shown.length) results.append(el("p", "No matching apps or menus.", inline ? "home-menu-empty" : "office-menu-empty"));
    results.hidden = false; input.setAttribute("aria-expanded", "true");
    highlight(input.value.trim() && shown.length ? 0 : -1, false);
    results.scrollTop = 0;
    return shown.length;
  };
  input.addEventListener("keydown", event => {
    if (input.disabled || event.isComposing) return;
    if (event.key === "Escape" && !inline) { event.preventDefault(); event.stopPropagation(); close(); return; }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      if (inline && results.hidden) return;
      event.preventDefault(); if (results.hidden) render();
      if (shown.length) {
        const next = active < 0 ? (event.key === "ArrowDown" ? 0 : shown.length - 1)
          : (active + (event.key === "ArrowDown" ? 1 : -1) + shown.length) % shown.length;
        if (next >= results.children.length) appendUntil(next + batchSize);
        highlight(next, true);
      }
    } else if (event.key === "Enter" && !results.hidden) {
      const entry = shown[active] ?? (shown.length === 1 ? shown[0] : undefined);
      if (entry) {
        event.preventDefault();
        if (event.metaKey || event.ctrlKey) window.open(options.href(entry), "_blank", "noopener,noreferrer");
        else select(entry);
      }
    } else if (event.key === "Tab" && !inline) close();
  });
  return { results, render, close };
}

export function headerMenuSearch(options: SearchOptions): { node: HTMLElement; ready(): void; dispose(): void } {
  const node = el("div", undefined, "office-header-search"), input = el("input");
  const { results, render, close } = menuSearchResults(input, options);
  input.disabled = true; node.append(icon("search"), input, results);
  input.addEventListener("input", render); input.addEventListener("focus", render);
  input.addEventListener("blur", event => { if (!(event.relatedTarget instanceof Node) || !node.contains(event.relatedTarget)) close(); });
  const outside = (event: Event): void => { if (event.target instanceof Node && !node.contains(event.target)) close(); };
  document.addEventListener("pointerdown", outside);
  let disposed = false;
  return { node, ready(): void { if (!disposed) input.disabled = false; }, dispose(): void {
    disposed = true; input.disabled = true; document.removeEventListener("pointerdown", outside); close(); results.replaceChildren();
  } };
}
