/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import type { RecordForm } from "./record-form.js";
import type { OnchangeWarning, RecordState } from "./record.js";

type Job = () => Promise<void>;
type Control = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
const watched = ["pointerdown", "pointermove", "pointerup", "pointercancel", "keydown", "keyup", "input", "change"] as const;
const openPopup = '[role="combobox"][aria-expanded="true"],[aria-haspopup][aria-expanded="true"]:not([aria-haspopup="false"])';
/** Inputs that do not tell where their caret is: a redraw could not put it back. */
const hiddenCaret = /^(?:email|number|date|datetime-local|month|time|week)$/;

/** What tells a control from the others across a redraw of the form. */
function controlIdentity(control: HTMLElement): string {
  return [control.tagName, control.dataset["focusKey"], control.getAttribute("name"), control.getAttribute("aria-label") ?? (control.matches("input,textarea,select") ? "" : control.textContent)].join("\n");
}
/** Remembers the control under `hosts` that has the focus, and its caret. The answer gives both to its twin after a redraw, or tells that there is none. */
export function keepFocus(hosts: () => readonly HTMLElement[]): () => boolean {
  const controls = (): HTMLElement[] => hosts().flatMap(host => [...host.querySelectorAll<HTMLElement>("input,textarea,select,button,a[href],[tabindex],[data-focus-key]")]);
  const active = controls().find(control => control === document.activeElement);
  if (!active || active.dataset["focusReturn"] !== undefined) return () => false;
  const identity = controlIdentity(active), alike = (): HTMLElement[] => controls().filter(control => controlIdentity(control) === identity);
  const position = alike().indexOf(active), text = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? active : undefined;
  const start = text?.selectionStart ?? null, end = text?.selectionEnd ?? null, whole = start === 0 && end === text?.value.length;
  return () => {
    const twin = alike()[position];
    if (!twin) return false;
    // Some buttons show only while their field has the focus, and a hidden one cannot take it.
    twin.style.visibility = "visible"; twin.focus(); twin.style.visibility = "";
    if (start !== null && (twin instanceof HTMLInputElement || twin instanceof HTMLTextAreaElement)) { if (whole) twin.select(); else twin.setSelectionRange(start, end); }
    return true;
  };
}

/** Follows what the user does with the form under `hosts`, to tell when it may be drawn again. */
export class FormUse {
  private pressed = false;
  private typing: { control: Control; text: string } | undefined;
  /** The dialogs under the form; one opened later covers it. */
  private readonly below = new Set(document.querySelectorAll("dialog[open]"));
  constructor(private readonly hosts: () => readonly HTMLElement[]) {
    for (const type of watched) document.addEventListener(type, this, true);
  }
  /** Whether a redraw would take something out of the user's hands: a press, typed text, an open list or dialog. */
  occupied(): boolean {
    if (this.pressed) return true;
    const hosts = this.hosts(), active = document.activeElement;
    // Asked again every 50 ms while a redraw waits: the state that lasts longest first, the search through the form last.
    if (active && hosts.some(host => host.contains(active)) && (this.typing?.control === active && this.typing.control.value === this.typing.text ||
      active instanceof HTMLInputElement && hiddenCaret.test(active.type) || active.closest(".code-field,.html-field") !== null)) return true;
    return [...document.querySelectorAll("dialog[open]")].some(dialog => !this.below.has(dialog) && !dialog.contains(hosts[0]!)) ||
      hosts.some(host => host.querySelector(openPopup) !== null);
  }
  /** Follows the pointer, and the control whose text or open list has not become a change yet. */
  handleEvent(event: Event): void {
    const { target, type } = event, key = event instanceof KeyboardEvent ? event.key : undefined;
    // A move without a button ends a press whose release was not told (over a scrollbar, outside the window).
    if (event instanceof MouseEvent && type.startsWith("pointer")) this.pressed = (event.buttons & 1) === 1;
    else if (key === " ") this.pressed = type === "keydown";
    const list = target instanceof HTMLSelectElement;
    if (type === "change" || type === "keydown" && (key === "Enter" || list && key === "Escape")) { if (target === this.typing?.control) this.typing = undefined; }
    else if (list ? type === "pointerdown" || type === "keydown" && key !== "Tab"
      : type === "input" && (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement)) {
      const control = target as Control;
      this.typing = { control, text: control.value };
    }
  }
  dispose(): void { for (const type of watched) document.removeEventListener(type, this, true); }
}

/** The edits of one record form. The form stays usable while the server computes what follows from an edit: a further edit is
 *  kept at once and computed behind it, an action (Save, a button) waits for all of them, and the form is drawn again only when
 *  nobody is in the middle of using it, so no click, focus or typed text is lost. */
export class FormChanges {
  /** The calls without an answer yet. */
  private readonly work = new Set<Promise<unknown>>();
  /** What the widgets asked for meanwhile (a search, a line dialog): it runs on the computed values. */
  private readonly jobs: Job[] = [];
  private action: Job | undefined;
  /** The text fields that take no typing while the action waits. */
  private readonly locked: (HTMLInputElement | HTMLTextAreaElement)[] = [];
  private running = 0;
  private owed = false;
  private focus: string | undefined;
  private readonly warnings: OnchangeWarning[] = [];
  private timer: ReturnType<typeof setTimeout> | undefined;
  private dead = false;
  private readonly use = new FormUse(() => this.owner.surface().hosts());
  constructor(private readonly owner: {
    readonly state: RecordState; surface(): RecordForm;
    /** Runs an edit or a widget's job and reports its failure; refuses it while an action holds the form. */
    run(job: Job): void;
    /** Runs an action, once every edit before it has been computed. */
    act(job: Job): void;
    render(focus: string | undefined): void;
    /** An edit was made, or its answer came. */
    changed(): void;
    warn(details: OnchangeWarning): void; report(error: unknown): void;
  }) {}
  /** Whether an edit still waits for its answer. */
  get travelling(): boolean { return this.work.size !== 0; }
  /** Whether an action waits behind the edits. */
  get queued(): boolean { return this.action !== undefined; }

  change(changes: Readonly<Record<string, unknown>>, focus: string | undefined): void {
    this.owner.run(async () => {
      this.owner.state.changeMany(changes);
      await this.commit(Object.keys(changes), focus);
    });
  }
  /** Computes what follows from an edit that is in the record already (a draft editor's). */
  commit(names: string | readonly string[], focus: string | undefined): Promise<void> {
    this.focus = focus; this.owed = true;
    return this.travel(this.owner.state.onchange(names));
  }
  /** A line's own onchange: its answer reaches the record as a change of the lines. The widget reports a failure. */
  hold(work: Promise<void>): void { void this.travel(work).catch(() => {}); }
  private async travel(work: Promise<OnchangeWarning | undefined | void>): Promise<void> {
    this.work.add(work); this.owner.changed();
    try {
      const warning = await work;
      if (warning) this.warnings.push(warning);
    } catch (error) {
      if (this.dead) return;
      // Nothing runs on top of an edit the server refused.
      this.release();
      throw error;
    } finally {
      this.work.delete(work);
      if (!this.dead) { this.owner.changed(); this.settle(); }
    }
  }
  /** Runs a widget's job behind the edits made before it. */
  run(job: Job): void { if (this.work.size) this.jobs.push(job); else this.start(job); }
  private start(job: Job): void {
    this.owner.run(async () => {
      this.running++;
      try { await job(); } finally { this.running--; this.settle(); }
    });
  }
  /** Runs an action behind the edits made before it. The first one asked for keeps its place. Text typed while it waits would
   *  come too late for it and go with the form, so the text fields take none. */
  act(job: Job): void {
    this.action ??= job; this.settle();
    if (this.queued) for (const control of this.owner.surface().controls())
      if ((control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement) && !control.readOnly) { control.readOnly = true; this.locked.push(control); }
  }
  /** Ends the wait of the action, with the jobs before it. */
  private release(): Job | undefined {
    const action = this.action;
    this.action = undefined; this.jobs.length = 0;
    for (const control of this.locked.splice(0)) control.readOnly = false;
    return action;
  }
  /** Waits for the edits; false when the server refused one, which its owner reports. */
  async settled(): Promise<boolean> {
    try { while (this.work.size) await Promise.all(this.work); return true; } catch { return false; }
  }
  /** Draws the form now if an edit still owes it that. */
  flush(): void {
    if (!this.owed || this.dead) return;
    this.owed = false;
    const active = document.activeElement;
    this.owner.render(this.owner.surface().focus() ?? (active === null || active === document.body ? this.focus : undefined));
    for (const details of this.warnings.splice(0)) this.owner.warn(details);
  }
  private settle(): void {
    clearTimeout(this.timer);
    if (this.dead || this.work.size) return;
    const action = this.action && this.release();
    if (action) this.owner.act(async () => { this.flush(); await action(); });
    for (const job of this.jobs.splice(0)) this.start(job);
    if (!this.owed) return;
    if (!this.running && !this.use.occupied()) this.flush();
    else this.timer = setTimeout(() => { try { this.settle(); } catch (error) { this.owner.report(error); } }, 50);
  }
  dispose(): void {
    this.dead = true; this.release(); clearTimeout(this.timer); this.use.dispose();
  }
}
