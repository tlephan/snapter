// The Settings dialog. Every change is saved and applied right away.

import { api, errorText } from "./api";
import { local } from "./platform";
import { shortcutLabel, toShortcut } from "./shortcuts";
import type { AppliedSettings, Settings, ShortcutProblems, ShortcutSetting } from "./types";
import { byId, onChoice, setChoice, toast } from "./ui";

const KEYS: readonly (readonly [string, string])[] = [
  ["Ctrl+C", "Copy the picture"],
  ["Ctrl+S", "Save to a file"],
  ["Ctrl+N", "New blank canvas"],
  ["Ctrl+V", "Paste a picture, onto a canvas if one is open"],
  ["Ctrl+O", "Open a picture"],
  ["Ctrl+Z / Ctrl+Y", "Undo / redo"],
  ["V A T C R O L P H N B X", "Pick a tool"],
  ["Ctrl+A", "Select everything you drew"],
  ["Shift+Click", "Select one more, or one less"],
  ["Ctrl+C / Ctrl+V", "Copy what is selected, and paste it on the same capture"],
  ["Ctrl+D", "Duplicate"],
  ["Delete", "Delete what is selected"],
  ["Arrows", "Move it by 1 pixel, with Shift by 10"],
  ["Shift", "While drawing: straight lines, squares, circles"],
  ["Ctrl+Scroll", "Zoom"],
  ["Ctrl+0 / Ctrl+1", "Fit in the window / 100%"],
  ["Space+drag", "Move the view"],
  ["Space", "In a recording: play or pause"],
  ["← / →", "In a recording: one frame back or on, with Shift a second"],
  ["I / O", "In a recording: start / end of the part to cut out"],
];

type Toggle =
  | "openEditor"
  | "autoCopy"
  | "includePointer"
  | "recordSound"
  | "recordMicrophone"
  | "recordPointer"
  | "closeToTray"
  | "launchAtStartup"
  | "autoDelete"
  | "agentAccess"
  | "checkUpdates";

/** The tab that a key leads to from `current`, as in any list of tabs; null if the key is for something else. */
export function tabAfter<T>(tabs: readonly T[], current: T, key: string): T | null {
  const at = tabs.indexOf(current);
  const steps: Record<string, number> = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: tabs.length - 1 };
  if (tabs.length === 0 || !Object.hasOwn(steps, key)) return null;
  // Past the last one it goes on with the first.
  return tabs[(steps[key]! + tabs.length) % tabs.length]!;
}

export class SettingsDialog {
  private readonly dialog = byId<HTMLDialogElement>("settings");
  private readonly tabs = [...byId("settings-tabs").querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  /** Ends the recording of a shortcut in progress. */
  private stopRecording: (() => void) | null = null;

  constructor(
    private settings: Settings,
    private problems: ShortcutProblems,
    private readonly onApplied: (settings: Settings, problems: ShortcutProblems) => void,
  ) {
    byId("btn-settings-close").addEventListener("click", () => this.dialog.close());
    this.dialog.addEventListener("close", () => this.stopRecording?.());
    byId("settings-tabs").addEventListener("click", (e) => {
      const tab = (e.target as Element).closest<HTMLButtonElement>('[role="tab"]');
      if (tab) this.select(tab);
    });
    byId("settings-tabs").addEventListener("keydown", (e) => {
      const tab = tabAfter(this.tabs, this.selected, e.key);
      if (!tab) return;
      e.preventDefault();
      this.select(tab);
      tab.focus();
    });
    // A click beside the dialog closes it.
    this.dialog.addEventListener("pointerdown", (e) => {
      if (e.target === this.dialog) this.dialog.close();
    });
    this.dialog.addEventListener("change", (e) => {
      const input = e.target as HTMLInputElement;
      const key = input.dataset.setting as Toggle | undefined;
      if (key) void this.save({ [key]: input.checked });
    });
    onChoice(byId("theme"), (theme) => void this.save({ theme: theme as Settings["theme"] }));
    onChoice(byId("captures-position"), (position) => {
      // Shown as well, if they were hidden: otherwise choosing would seem to do nothing.
      void this.save({ capturesPosition: position as Settings["capturesPosition"], showCaptures: true });
    });
    for (const field of this.dialog.querySelectorAll<HTMLElement>(".shortcut-field")) {
      const setting = field.dataset.setting as ShortcutSetting;
      field.querySelector(".shortcut-key")!.addEventListener("click", (e) => {
        this.record(setting, e.currentTarget as HTMLButtonElement);
      });
      field.querySelector(".shortcut-off")!.addEventListener("click", () => void this.save({ [setting]: "" }));
    }
    byId("btn-keyboard-settings").addEventListener("click", () => void api.openKeyboardSettings());
    byId("btn-download").addEventListener("click", () => void api.openDownloadPage());
    byId("keys").append(
      ...KEYS.flatMap(([keys, what]) => {
        const [dt, dd] = [document.createElement("dt"), document.createElement("dd")];
        const kbd = document.createElement("kbd");
        kbd.textContent = local(keys);
        dt.append(kbd);
        dd.textContent = what;
        return [dt, dd];
      }),
    );
    this.show();
  }

  get isOpen(): boolean {
    return this.dialog.open;
  }

  open(): void {
    if (this.dialog.open) return;
    byId("shortcut-note").hidden = true;
    this.show();
    this.dialog.showModal();
    // On the tab it was left on, not on the first one.
    this.selected.focus();
  }

  private get selected(): HTMLButtonElement {
    return this.tabs.find((tab) => tab.getAttribute("aria-selected") === "true") ?? this.tabs[0]!;
  }

  /** Shows what belongs to a tab, and nothing else. */
  private select(selected: HTMLButtonElement): void {
    if (selected === this.selected) return;
    for (const tab of this.tabs) {
      const on = tab === selected;
      tab.setAttribute("aria-selected", String(on));
      // Tab leaves the list, and the arrow keys move in it.
      tab.tabIndex = on ? 0 : -1;
      byId(`settings-panel-${tab.dataset.tab}`).hidden = !on;
    }
    byId("settings-panels").scrollTop = 0;
  }

  /** They were changed elsewhere: on the bar of a recording. */
  update(settings: Settings): void {
    this.settings = settings;
    if (!this.stopRecording) this.show();
    this.onApplied(settings, this.problems);
  }

  private show(): void {
    const { settings, problems } = this;
    for (const input of this.dialog.querySelectorAll<HTMLInputElement>("input[data-setting]")) {
      input.checked = settings[input.dataset.setting as Toggle];
    }
    byId<HTMLInputElement>("settings").querySelector<HTMLInputElement>('[data-setting="autoCopy"]')!.disabled =
      !settings.openEditor;
    setChoice(byId("theme"), settings.theme);
    setChoice(byId("captures-position"), settings.capturesPosition);
    for (const field of this.dialog.querySelectorAll<HTMLElement>(".shortcut-field")) {
      const shortcut = settings[field.dataset.setting as ShortcutSetting];
      field.querySelector(".shortcut-key")!.textContent = shortcutLabel(shortcut);
      field.querySelector<HTMLElement>(".shortcut-off")!.hidden = !shortcut;
      field.classList.toggle("unavailable", problems.unavailableShortcuts.includes(shortcut));
    }
    if (problems.unavailableShortcuts.length > 0) {
      const names = problems.unavailableShortcuts.map(shortcutLabel).join(", ");
      this.note(`Another app uses ${names}, so it doesn't work here. Choose other keys.`);
    }
    byId("snipping-note").hidden = !problems.printScreenTaken;
    // Seen from every tab.
    byId("tab-shortcuts").classList.toggle("attention", problems.unavailableShortcuts.length > 0 || problems.printScreenTaken);
  }

  /** Says that there is a new version, or no longer. */
  showUpdate(version: string | null): void {
    byId("update").hidden = version === null;
    byId("update-version").textContent = version;
    // Seen from every tab.
    byId("tab-about").classList.toggle("attention", version !== null);
  }

  private note(text: string): void {
    const el = byId("shortcut-note");
    el.textContent = text;
    el.hidden = false;
  }

  /** Saves and applies a change, also one that is made outside the dialog. */
  async save(change: Partial<Settings>): Promise<void> {
    const wanted = { ...this.settings, ...change };
    try {
      const applied: AppliedSettings = await api.saveSettings(wanted);
      this.settings = applied.settings;
      this.problems = applied;
      byId("shortcut-note").hidden = true;
      this.show();
      for (const key of ["captureShortcut", "screenShortcut", "repeatShortcut", "recordShortcut"] as const) {
        const asked = change[key];
        if (asked && applied.settings[key] !== asked) this.note(`Another app uses ${shortcutLabel(asked)}. Choose other keys.`);
      }
      this.onApplied(applied.settings, applied);
    } catch (err) {
      this.show();
      toast(`Couldn't save the settings: ${errorText(err)}`, { kind: "error" });
    }
  }

  private record(setting: ShortcutSetting, button: HTMLButtonElement): void {
    this.stopRecording?.();
    // The shortcuts in use would start a capture instead of getting here.
    void api.pauseShortcuts(true);
    button.textContent = "Press the new keys…";
    button.classList.add("recording");

    const stop = (shortcut: string | null) => {
      if (this.stopRecording !== cancel) return;
      this.stopRecording = null;
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKey, true);
      window.removeEventListener("blur", cancel);
      button.removeEventListener("blur", cancel);
      button.classList.remove("recording");
      const done = shortcut === null ? Promise.resolve(this.show()) : this.save({ [setting]: shortcut });
      void done.then(() => api.pauseShortcuts(false));
    };
    const cancel = () => stop(null);
    const onKey = (e: KeyboardEvent) => {
      // Windows reports Print Screen only when it is let go.
      if (e.type === "keyup" && e.code !== "PrintScreen") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === "Escape") return cancel();
      const shortcut = toShortcut(e);
      if (shortcut) stop(shortcut);
    };
    this.stopRecording = cancel;
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKey, true);
    window.addEventListener("blur", cancel);
    button.addEventListener("blur", cancel);
  }
}
