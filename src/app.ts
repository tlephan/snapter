// Ties the window together: the toolbar, the panel, the captures, and the editor between them.

import { listen } from "@tauri-apps/api/event";
import { api, errorText, videoUrl } from "./api";
import { cutsToJson, type Cuts } from "./cuts";
import { Editor, closeImages } from "./editor";
import { Filmstrip } from "./filmstrip";
import { icon, lineSample } from "./icons";
import {
  SIZE_RANGE,
  hasColor,
  hasFill,
  hasLineStyle,
  hasShadow,
  isComplete,
  parseDoc,
  pictureFiles,
  type Doc,
  type DrawnType,
  type Fill,
  type Item,
  type LineStyle,
} from "./model";
import { adapt, isCommand, local } from "./platform";
import { FRAME, Player } from "./player";
import { flatten, thumbnail, type Images } from "./render";
import { Saver } from "./saver";
import { SettingsDialog } from "./settings";
import { keyOf, shortcutLabel } from "./shortcuts";
import { duration, shortDate } from "./time";
import { LINE_STYLES, PALETTE, TOOLS, parseStyles, type ToolName } from "./tools";
import type {
  Bootstrap,
  CaptureInfo,
  CaptureMode,
  Captured,
  DrawRequest,
  Pixels,
  Settings,
  ShortcutProblems,
  ShortcutSetting,
  Stored,
  Update,
} from "./types";
import { byId, onChoice, setChoice, toast } from "./ui";

/** What `saver.ts` needs to save a capture's edits, also after another one was opened. */
interface Drawn {
  doc: Doc;
  images: Images;
  size: { w: number; h: number };
}
/** The same for a recording. */
interface Cut {
  cuts: Cuts;
}
type Edits = Drawn | Cut;

const SIZE_LABELS: Record<DrawnType, string> = {
  arrow: "Width",
  line: "Width",
  rect: "Line width",
  ellipse: "Line width",
  pen: "Width",
  marker: "Width",
  text: "Text size",
  callout: "Text size",
  step: "Size",
  blur: "Strength",
};
const GONE = "This capture is no longer in the library";
/** How often to look for captures that are old enough to be deleted. */
const OLD_INTERVAL = 60 * 60 * 1000;
/** How often to ask for a new version. Rust asks GitHub once a day at most. */
const UPDATE_INTERVAL = 60 * 60 * 1000;
/** For an AI agent. */
const MISSING_EDITS = "Some of what the user drew on this capture can't be read, so it may show what they hid.";

export class App {
  private editor!: Editor;
  private player!: Player;
  private strip!: Filmstrip;
  private dialog!: SettingsDialog;
  private settings!: Settings;
  private openId: string | null = null;
  /** The capture that was asked for last. It may still be loading. */
  private wantedId: string | null = null;
  /** Old captures that couldn't be deleted. They aren't tried again until the next start. */
  private readonly undeletable = new Set<string>();
  /** A version that is newer than this one. */
  private newVersion: string | null = null;
  /** The same, until the user is told. In the tray nobody would see it, so that waits for the window. */
  private untold: string | null = null;
  private isShown = false;
  /** Counts openings, so one that is overtaken by the next stops. */
  private turn = 0;
  private toolsTimer = 0;
  /** A recording is being copied or saved. */
  private isExporting = false;
  /** Everything that is being copied or saved. Quitting waits for it. */
  private readonly results = new Set<Promise<unknown>>();
  /**
   * What was selected on a capture when its picture was copied. `count` tells whether that is still
   * what was copied last, in any app.
   */
  private copied: { id: string; items: readonly Item[]; count: Promise<number> } | null = null;
  /**
   * Some of what was drawn on the open capture couldn't be read, so it isn't shown. The next edit
   * makes what is shown the capture's edits.
   */
  private isMissingEdits = false;
  /** Shows that there are more colors, and the chosen one if it isn't in the palette. */
  private readonly customColor = document.createElement("button");

  private readonly saver = new Saver<Edits>({
    save: (id, edits) => this.saveEdits(id, edits),
    isHopeless: (err) => errorText(err) === GONE,
    onError: (err) => toast(`Couldn't save your changes, trying again: ${errorText(err)}`, { kind: "error" }),
  });

  async start(): Promise<void> {
    adapt();
    // First, so that nothing is missed while the rest loads.
    let ready = () => {};
    const started = new Promise<void>((resolve) => (ready = resolve));
    await Promise.all([
      listen<Captured>("capture:new", (e) => void started.then(() => this.onCaptured(e.payload))),
      listen<Stored>("capture:stored", (e) => void started.then(() => this.onStored(e.payload))),
      listen<DrawRequest>("agent:draw", (e) => void started.then(() => this.drawForAgent(e.payload))),
      listen<Settings>("settings:changed", (e) => void started.then(() => this.dialog.update(e.payload))),
      listen<boolean>("recording:active", (e) => void started.then(() => this.showRecording(e.payload))),
      listen<string>("recording:failed", (e) => void toast(`The recording failed: ${e.payload}`, { kind: "error" })),
      listen<number>("recording:progress", (e) => this.say(`Leaving out what you cut: ${e.payload}%`)),
      listen("app:shown", () => void started.then(() => this.onShown(true))),
      listen("app:hidden", () => void started.then(() => this.onShown(false))),
      listen("app:quit-requested", () => void this.quit()),
    ]);

    let data: Bootstrap;
    try {
      data = await api.bootstrap();
    } catch (err) {
      toast(`Snapter couldn't start properly: ${errorText(err)}`, { kind: "error", duration: 60_000 });
      await api.appReady();
      return;
    }
    this.settings = data.settings;
    this.applyTheme();
    this.editor = new Editor(byId<HTMLCanvasElement>("canvas"), byId<HTMLTextAreaElement>("text-box"), parseStyles(data.tools), {
      onEdit: () => this.onEdit(),
      onChange: () => this.showState(),
      onStyles: () => this.keepStyles(),
    });
    this.player = new Player({
      onEdit: () => this.onCut(),
      onChange: () => this.showState(),
      onError: () => toast("This recording can't be played. Its file may be damaged or gone.", { kind: "error" }),
    });
    this.strip = new Filmstrip(byId("shots"), {
      onOpen: (id) => {
        this.expandStrip(false);
        void this.open(id);
      },
      onDelete: (id) => void this.deleteCapture(id),
      onKeep: (id, keep) => void this.keepCapture(id, keep),
      loadMore: (id) => api.listCaptures(id),
      isColumn: () => this.settings.capturesPosition === "left" && !byId("strip").classList.contains("expanded"),
    });
    this.strip.fill(data.captures, data.pageSize);
    this.dialog = new SettingsDialog(data.settings, data, (settings, problems) => this.onSettings(settings, problems));
    byId("data-dir").textContent = data.dataDir;
    byId("version").textContent = data.version;
    this.buildToolbar();
    this.buildPanel();
    this.wire();
    this.showShortcuts(data);
    this.showCaptures(data.settings.showCaptures);
    this.showState();
    ready();
    // Unless a capture came in while starting, continue with the last one.
    const latest = data.captures[0];
    if (latest && this.turn === 0) await this.open(latest.id);
    await api.appReady();
    void this.deleteOld();
    void this.checkForUpdate();
    window.setInterval(() => void this.checkForUpdate(), UPDATE_INTERVAL);
  }

  /* ---------------------------------------------------------------- captures */

  private onCaptured({ capture, open }: Captured): void {
    this.strip.add(capture, false);
    if (!open) return;
    this.expandStrip(false);
    void this.open(capture.id, true).finally(() => api.showWindow());
  }

  private onStored({ id, copied, error }: Stored): void {
    if (id) this.strip.refresh(id);
    const what = id && this.strip.info(id)?.duration != null ? "recording" : "capture";
    if (error) toast(id ? `The ${what} had a problem: ${error}` : `The capture failed: ${error}`, { kind: "error" });
    else if (copied) this.say("Copied to the clipboard");
  }

  private async open(id: string, isNew = false): Promise<void> {
    this.wantedId = id;
    if (id === this.openId) return;
    const turn = ++this.turn;
    this.player.pause();
    // What is being typed on the one before belongs to it.
    this.editor.endTyping();
    const saving = this.saver.flush();
    try {
      // A new capture has no edits, and must not wait for the ones of another.
      if (!isNew) await saving;
      const length = this.strip.info(id)?.duration ?? null;
      if (length !== null) return await this.openRecording(id, length, turn, isNew);
      const [pixels, json] = await Promise.all([api.loadImage(id), isNew ? null : api.loadEdits(id)]);
      const image = await createImageBitmap(new ImageData(pixels.data, pixels.width, pixels.height));
      // Edits that couldn't be saved yet are newer than the file.
      const unsaved = this.unsavedDoc(id);
      const doc = unsaved ?? parseDoc(json, { w: pixels.width, h: pixels.height });
      const images = { image, pictures: await this.loadPictures(id, doc) };
      if (turn !== this.turn) return closeImages(images);
      this.setOpenId(id);
      this.isMissingEdits = !unsaved && !isComplete(json, doc);
      this.player.close();
      this.editor.open(pixels, images, doc);
      this.strip.select(id);
      this.showState();
    } catch (err) {
      if (turn !== this.turn) return;
      if (errorText(err) === GONE) this.forget(id);
      toast(`Couldn't open the capture: ${errorText(err)}`, { kind: "error" });
    }
  }

  private setOpenId(id: string | null): void {
    this.openId = id;
    void api.captureOpened(id);
  }

  private async openRecording(id: string, length: number, turn: number, isNew: boolean): Promise<void> {
    const unsaved = this.saver.peek(id);
    const json = unsaved && "cuts" in unsaved ? cutsToJson(unsaved.cuts) : isNew ? null : await api.loadEdits(id);
    if (turn !== this.turn) return;
    this.setOpenId(id);
    this.editor.close();
    this.player.open(videoUrl(id), length, json);
    this.strip.select(id);
    this.showState();
  }

  /** What is drawn on a capture and isn't on the disk yet. */
  private unsavedDoc(id: string): Doc | undefined {
    const unsaved = this.saver.peek(id);
    return unsaved && "doc" in unsaved ? unsaved.doc : undefined;
  }

  /** The pictures on a canvas. One that can't be loaded is left out: the rest still shows. */
  private async loadPictures(id: string, doc: Doc): Promise<Images["pictures"]> {
    const pictures: Images["pictures"] = new Map();
    await Promise.all(
      pictureFiles(doc).map(async (file) => {
        try {
          pictures.set(file, await api.loadPicture(id, file));
        } catch (err) {
          void api.log("warn", `can't load ${file} of ${id}: ${errorText(err)}`);
          toast("A picture on this canvas couldn't be loaded.", { kind: "error" });
        }
      }),
    );
    return pictures;
  }

  private async newCanvas(): Promise<void> {
    try {
      await this.openNew(await api.newCanvas());
      // The panel then says what to do with it, and a pasted picture can be moved.
      this.editor.setTool("select");
    } catch (err) {
      toast(`Couldn't make a canvas: ${errorText(err)}`, { kind: "error" });
    }
  }

  private async deleteCapture(id: string): Promise<void> {
    try {
      if (await this.recycle(id)) toast(local("Moved to the Recycle Bin"));
    } catch (err) {
      toast(errorText(err), { kind: "error" });
    }
  }

  private async keepCapture(id: string, keep: boolean): Promise<void> {
    try {
      await api.keepCapture(id, keep);
      this.strip.setKept(id, keep);
    } catch (err) {
      toast(`Couldn't change whether it is kept: ${errorText(err)}`, { kind: "error" });
    }
  }

  /**
   * Deletes the captures that are older than 60 days, if the user wants that, and looks again in an
   * hour: the app may run for weeks. What is in use stays until a later time.
   */
  private async deleteOld(): Promise<void> {
    let count = 0;
    try {
      for (const id of this.settings.autoDelete ? await api.oldCaptures() : []) {
        // Edits on their way to the disk still count as unsaved.
        await this.saver.flush();
        // Each takes most of a second, so a lot may have happened since the one before.
        if (!this.settings.autoDelete || this.results.size > 0) break;
        const inUse = id === this.openId || id === this.wantedId || this.saver.peek(id) !== undefined;
        // It may be kept only since they were looked for.
        if (inUse || this.strip.info(id)?.keep || this.undeletable.has(id)) continue;
        try {
          if (await this.recycle(id)) count++;
        } catch (err) {
          // Without a Recycle Bin it is the same for all of them, so the others wait.
          this.undeletable.add(id);
          throw err;
        }
      }
    } catch (err) {
      void api.log("warn", `couldn't delete old captures: ${errorText(err)}`);
    }
    if (count > 0) {
      this.say(local(`Moved ${count} old ${count === 1 ? "capture" : "captures"} to the Recycle Bin`));
      void api.log("info", `moved ${count} old capture(s) to the Recycle Bin`);
    }
    window.setTimeout(() => void this.deleteOld(), OLD_INTERVAL);
  }

  /**
   * Moves a capture to the Recycle Bin. Returns false if it was gone already. If Windows can't, it
   * comes back, and this fails.
   */
  private async recycle(id: string): Promise<boolean> {
    const capture = this.strip.info(id);
    if (id === this.openId) this.editor.endTyping();
    const unsaved = this.saver.peek(id);
    this.saver.forget(id);
    // Off the window right away: Windows takes most of a second to fill the Recycle Bin.
    this.forget(id);
    await this.saver.flush();
    try {
      await api.deleteCapture(id);
    } catch (err) {
      if (errorText(err) === GONE) return false;
      if (capture) this.strip.add(capture, true);
      if (unsaved) this.saver.change(id, unsaved);
      this.showState();
      throw err;
    }
    // Scrolling may have listed it again while Windows was still at it.
    if (this.strip.info(id)) this.forget(id);
    return true;
  }

  /** Takes a deleted capture off the window. */
  private forget(id: string): void {
    const next = this.strip.neighbor(id);
    this.strip.remove(id);
    if (id !== this.openId) return this.showState();
    this.setOpenId(null);
    this.strip.select(null);
    this.editor.close();
    this.player.close();
    if (next) void this.open(next);
  }

  /** Starts a recording, or ends the one there is. */
  private record(): void {
    this.editor.endTyping();
    this.player.pause();
    void api.recordVideo();
  }

  private capture(mode: CaptureMode, delay = 0): void {
    this.editor.endTyping();
    this.player.pause();
    void api.capture(mode, delay);
  }

  /* ---------------------------------------------------------------- saving */

  private onEdit(): void {
    const images = this.editor.drawnOn;
    if (!this.openId || !images) return;
    this.isMissingEdits = false;
    this.saver.change(this.openId, { doc: this.editor.doc, images, size: this.editor.imageSize });
  }

  private onCut(): void {
    if (this.openId) this.saver.change(this.openId, { cuts: this.player.cuts });
  }

  private async saveEdits(id: string, edits: Edits): Promise<void> {
    if ("cuts" in edits) return api.saveEdits(id, cutsToJson(edits.cuts));
    const { doc, images, size } = edits;
    let preview: Pixels | null = null;
    try {
      // Now: once another capture is open, this one's images are let go.
      preview = thumbnail(size, images, doc);
    } catch (err) {
      void api.log("warn", `no new preview: ${errorText(err)}`);
    }
    await api.saveEdits(id, JSON.stringify(doc));
    if (!preview) return;
    await api.saveThumb(id, preview);
    this.strip.refresh(id);
  }

  private keepStyles(): void {
    clearTimeout(this.toolsTimer);
    this.toolsTimer = window.setTimeout(() => void api.saveTools(this.editor.styles), 500);
  }

  private async quit(): Promise<void> {
    void api.quitRequestReceived();
    if (this.editor) {
      this.editor.endTyping();
      void api.saveTools(this.editor.styles);
      if (!(await this.saver.flush())) {
        await api.showWindow();
        toast("Your last changes couldn't be saved.", {
          kind: "error",
          duration: 60_000,
          action: "Quit anyway",
          onAction: () => void api.quitApp(),
        });
        return;
      }
      if (this.results.size > 0) return this.quitLater();
    }
    await api.quitApp();
  }

  /** Quits when everything is copied and saved: ending now would leave half a file. */
  private async quitLater(): Promise<void> {
    await api.showWindow();
    toast("Snapter quits when your file is ready.", {
      duration: 60_000,
      action: "Quit now",
      onAction: () => void api.quitApp(),
    });
    const results = await Promise.allSettled(this.results);
    // The user has to see what went wrong.
    if (results.some((r) => r.status === "rejected")) return;
    // Once more: something may have been drawn meanwhile.
    await this.quit();
  }

  /** Has quitting wait for `result`. */
  private async track<T>(result: Promise<T>): Promise<T> {
    this.results.add(result);
    try {
      return await result;
    } finally {
      this.results.delete(result);
    }
  }

  /* ---------------------------------------------------------------- results */

  /**
   * Always copies the finished picture, also with something selected: what was just drawn is, and
   * the picture is what other apps get. `items` can then be pasted on the same capture.
   */
  private async copy(items: readonly Item[] = []): Promise<void> {
    if (this.player.isOpen) return this.export("copy");
    const image = this.editor.render();
    if (!image || !this.openId) return;
    const count = this.track(api.copyImage(image));
    this.copied = items.length > 0 ? { id: this.openId, items, count } : null;
    try {
      await count;
      this.say("Copied to the clipboard");
    } catch (err) {
      toast(`Couldn't copy: ${errorText(err)}`, { kind: "error" });
    }
  }

  private async save(): Promise<void> {
    if (this.player.isOpen) return this.export("save");
    const image = this.editor.render();
    if (!image || !this.openId) return;
    try {
      this.onSaved(await this.track(api.saveImage(this.openId, image)));
    } catch (err) {
      toast(`Couldn't save: ${errorText(err)}`, { kind: "error" });
    }
  }

  private onSaved(name: string | null): void {
    if (name) toast(`Saved ${name}`, { action: "Show in folder", onAction: () => void api.showSavedFile(), duration: 6000 });
  }

  /** Copies or saves the open recording. With cuts, a new file has to be made, which takes a while. */
  private async export(to: "copy" | "save"): Promise<void> {
    const { openId, player } = this;
    if (!openId || this.isExporting) return;
    this.isExporting = true;
    this.showState();
    try {
      if (to === "save") this.onSaved(await this.track(api.saveRecording(openId, player.keep)));
      else {
        await this.track(api.copyRecording(openId, player.keep));
        this.say("Copied to the clipboard");
      }
    } catch (err) {
      toast(`Couldn't ${to}: ${errorText(err)}`, { kind: "error" });
    } finally {
      this.isExporting = false;
      this.showState();
    }
  }

  /** Makes a capture of what the open recording shows now. */
  private async takeFrame(): Promise<void> {
    this.player.pause();
    try {
      const picture = this.player.picture();
      if (picture) await this.openNew(await api.importImage(picture));
    } catch (err) {
      toast(`Couldn't make a picture: ${errorText(err)}`, { kind: "error" });
    }
  }

  private async openNew(info: CaptureInfo): Promise<void> {
    this.strip.add(info, true);
    this.expandStrip(false);
    await this.open(info.id, true);
  }

  /** An AI agent asked for a capture, and the user allows that. */
  private async drawForAgent({ request, id }: DrawRequest): Promise<void> {
    try {
      await api.drawn(request, await this.finished(id));
    } catch (err) {
      await api.notDrawn(request, errorText(err));
    }
  }

  /** The finished picture of any capture. What the user has open, and is doing, stays as it is. */
  private async finished(id: string): Promise<Pixels> {
    const open = id === this.openId ? this.editor.peek() : null;
    if (open && this.isMissingEdits) throw new Error(MISSING_EDITS);
    if (open) return open;
    // Its last edits may be on their way to the disk. Those that can't be saved are still here.
    await this.saver.flush();
    const [pixels, json] = await Promise.all([api.loadImage(id, true), api.loadEdits(id)]);
    const unsaved = this.unsavedDoc(id);
    const doc = unsaved ?? parseDoc(json, { w: pixels.width, h: pixels.height });
    if (!unsaved && !isComplete(json, doc)) throw new Error(MISSING_EDITS);
    const image = await createImageBitmap(new ImageData(pixels.data, pixels.width, pixels.height));
    const images = { image, pictures: await this.loadPictures(id, doc) };
    try {
      return flatten(pixels, images, doc);
    } finally {
      closeImages(images);
    }
  }

  /** `files` are the pictures on the clipboard. */
  private async paste(files: readonly Blob[]): Promise<void> {
    if (!(await this.pasteItems())) await this.takePictures(files);
  }

  /** Pastes what was selected with the last copy. Returns false if the clipboard is meant instead. */
  private async pasteItems(): Promise<boolean> {
    const { copied } = this;
    // Not onto what is out of sight, under all captures.
    if (!copied || copied.id !== this.openId || byId("strip").classList.contains("expanded")) return false;
    try {
      // In this order: the copy may still be on its way to the clipboard.
      if ((await copied.count) !== (await api.clipboardCount())) return false;
    } catch {
      return false; // It never got there.
    }
    // Another capture may have been opened meanwhile.
    if (copied.id === this.openId) copied.items = this.editor.paste(copied.items);
    return true;
  }

  /** Adds pictures from files or the clipboard as new captures, and opens the last one. */
  private async importPictures(files: readonly Blob[]): Promise<void> {
    let last: CaptureInfo | null = null;
    for (const file of files) {
      try {
        last = await api.importImage(await readPicture(file));
        this.strip.add(last, true);
      } catch (err) {
        this.onPictureError(err);
      }
    }
    if (last) await this.openNew(last);
  }

  /** The open capture if it is a canvas, and not out of sight under all captures. */
  private get canvasId(): string | null {
    if (!this.openId || byId("strip").classList.contains("expanded")) return null;
    return this.strip.info(this.openId)?.canvas ? this.openId : null;
  }

  /** Pasted or dropped pictures go onto the open canvas. Without one, each is a new capture. */
  private async takePictures(files: readonly Blob[]): Promise<void> {
    const id = this.canvasId;
    if (!id) return this.importPictures(files);
    for (const [i, file] of files.entries()) {
      if (i > 0 && id !== this.openId) {
        toast("Not all pictures are on the canvas: another capture was opened meanwhile.");
        return;
      }
      await this.putOnCanvas(id, file);
    }
  }

  private async putOnCanvas(id: string, file: Blob): Promise<void> {
    try {
      const pixels = await readPicture(file);
      const name = await api.addPicture(id, pixels);
      const picture = await createImageBitmap(new ImageData(pixels.data, pixels.width, pixels.height));
      if (id === this.openId) this.editor.addPicture(name, picture);
      else picture.close();
    } catch (err) {
      this.onPictureError(err);
    }
  }

  private onPictureError(err: unknown): void {
    const unreadable = err instanceof DOMException;
    toast(unreadable ? "This file isn't a picture Snapter can read." : errorText(err), { kind: "error" });
  }

  private async pasteFromMenu(): Promise<void> {
    try {
      for (const item of await navigator.clipboard.read()) {
        const type = item.types.find((t) => t.startsWith("image/"));
        if (type) return await this.takePictures([await item.getType(type)]);
      }
      toast("There is no picture on the clipboard.");
    } catch {
      toast(local("Press Ctrl+V to paste the picture."));
    }
  }

  /* ---------------------------------------------------------------- new versions */

  /** Shows whether there is a new version, if the user wants to know. */
  private async checkForUpdate(): Promise<void> {
    let update: Update | null = null;
    try {
      if (this.settings.checkUpdates) update = await api.checkForUpdate();
    } catch (err) {
      void api.log("warn", `couldn't check for a new version: ${errorText(err)}`);
    }
    // It may have been turned off meanwhile.
    this.newVersion = this.settings.checkUpdates ? (update?.version ?? null) : null;
    this.dialog.showUpdate(this.newVersion);
    const button = byId("btn-settings");
    button.classList.toggle("attention", this.newVersion !== null);
    button.title = local("Settings (Ctrl+,)") + (this.newVersion ? `: Snapter ${this.newVersion} is available` : "");
    if (update?.isNew || !this.newVersion) this.untold = this.newVersion;
    this.tellVersion();
  }

  /** Tells the user about a new version, once. */
  private tellVersion(): void {
    if (!this.untold || !this.isShown) return;
    toast(`Snapter ${this.untold} is available.`, { action: "Download", onAction: () => void api.openDownloadPage(), duration: 10_000 });
    this.untold = null;
  }

  /* ---------------------------------------------------------------- building */

  private buildToolbar(): void {
    byId("tools").append(
      ...TOOLS.map((tool) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "btn quiet tool";
        button.dataset.tool = tool.name;
        button.title = `${tool.label} (${tool.key.toUpperCase()})`;
        button.innerHTML = `${icon(tool.icon)}<span>${tool.label}</span>`;
        return button;
      }),
    );
    byId("tools").addEventListener("click", (e) => {
      const name = (e.target as Element).closest<HTMLElement>(".tool")?.dataset.tool;
      if (name) this.pickTool(name as ToolName);
    });
  }

  private buildPanel(): void {
    const swatches = byId("swatches");
    swatches.append(
      ...PALETTE.map(({ color, name }) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "swatch";
        button.dataset.color = color;
        button.title = name;
        button.setAttribute("aria-label", name);
        button.style.setProperty("--swatch", color);
        return button;
      }),
    );
    this.customColor.type = "button";
    this.customColor.className = "swatch custom";
    this.customColor.title = "Another color";
    this.customColor.setAttribute("aria-label", "Another color");
    swatches.append(this.customColor);
    swatches.addEventListener("click", (e) => {
      const color = (e.target as Element).closest<HTMLElement>("[data-color]")?.dataset.color;
      if (color) this.editor.setStyle({ color });
    });
    const picker = byId<HTMLInputElement>("color-picker");
    this.customColor.addEventListener("click", () => {
      // The picker opens below this input. It is wide enough for it: below the button itself, at
      // the edge of the window, most of the picker would be cut off.
      picker.style.top = `${this.customColor.getBoundingClientRect().bottom}px`;
      picker.showPicker();
    });
    picker.addEventListener("input", () => this.editor.setStyle({ color: picker.value }));
    byId<HTMLInputElement>("size").addEventListener("input", (e) => {
      this.editor.setStyle({ size: Number((e.target as HTMLInputElement).value) });
    });
    byId<HTMLInputElement>("shadow").addEventListener("change", (e) => {
      this.editor.setStyle({ shadow: (e.target as HTMLInputElement).checked });
    });
    onChoice(byId("fill"), (fill) => this.editor.setStyle({ fill: fill as Fill }));
    this.buildLineStyles();
    byId("btn-duplicate").addEventListener("click", () => this.editor.duplicateSelected());
    byId("btn-front").addEventListener("click", () => this.editor.restackSelected("front"));
    byId("btn-back").addEventListener("click", () => this.editor.restackSelected("back"));
    byId("btn-delete-item").addEventListener("click", () => this.editor.deleteSelected());
    const click = (id: string, f: () => void) => byId(id).addEventListener("click", f);
    click("btn-part-start", () => this.player.setEdge("from"));
    click("btn-part-end", () => this.player.setEdge("to"));
    click("btn-cut-out", () => this.player.cutOut());
    click("btn-keep-only", () => this.player.keepOnly());
    click("btn-restore", () => this.player.restore());
    click("btn-frame", () => void this.takeFrame());
    // A press on the panel must not end the text that is being typed: the color is for it.
    byId("panel").addEventListener("pointerdown", (e) => {
      const target = e.target as HTMLElement;
      if (!byId("text-box").hidden && !target.matches("input")) e.preventDefault();
    });
  }

  /** The list that opens below the line style's button, with every style drawn. */
  private buildLineStyles(): void {
    const list = byId("line-styles");
    list.append(
      ...LINE_STYLES.map(({ lineStyle, name }) => {
        const button = document.createElement("button");
        button.type = "button";
        button.dataset.value = lineStyle;
        button.title = name;
        button.setAttribute("aria-label", name);
        button.innerHTML = lineSample(lineStyle, 149);
        return button;
      }),
    );
    onChoice(list, (lineStyle) => {
      list.hidePopover();
      this.editor.setStyle({ lineStyle: lineStyle as LineStyle });
    });
    list.addEventListener("beforetoggle", () => {
      const at = byId("line-style").getBoundingClientRect();
      list.style.left = `${at.left}px`;
      list.style.top = `${at.bottom + 4}px`;
      list.style.width = `${at.width}px`;
    });
    list.addEventListener("toggle", (e) => {
      if (e.newState === "open") list.querySelector<HTMLElement>('[aria-pressed="true"]')?.focus();
    });
    list.addEventListener("keydown", (e) => {
      const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
      if (step === 0) return;
      e.preventDefault();
      const buttons = [...list.querySelectorAll("button")];
      const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
      buttons.at((at + step) % buttons.length)?.focus();
    });
  }

  private wire(): void {
    const click = (id: string, f: () => void) => byId(id).addEventListener("click", f);
    click("btn-capture", () => this.capture("area"));
    click("btn-record", () => this.record());
    click("btn-canvas", () => void this.newCanvas());
    click("btn-empty-capture", () => this.capture("area"));
    click("btn-empty-record", () => this.record());
    click("btn-empty-open", () => byId("file").click());
    click("btn-undo", () => this.undo());
    click("btn-redo", () => this.redo());
    click("btn-copy", () => void this.copy());
    click("btn-save", () => void this.save());
    click("btn-settings", () => this.dialog.open());
    click("btn-crop-apply", () => this.editor.endCrop(true));
    click("btn-crop-cancel", () => this.editor.endCrop(false));
    click("btn-crop-reset", () => this.editor.resetCrop());
    click("btn-zoom", () => this.editor.zoomTo(1));
    click("btn-zoom-in", () => this.editor.zoomBy(1.25));
    click("btn-zoom-out", () => this.editor.zoomBy(0.8));
    click("btn-fit", () => this.editor.fit());
    click("btn-open-dir", () => void api.openDataDir());
    click("btn-all", () => this.expandStrip(!byId("strip").classList.contains("expanded")));
    click("btn-row", () => {
      const showCaptures = byId("strip").classList.contains("collapsed");
      this.showCaptures(showCaptures);
      void this.dialog.save({ showCaptures });
    });

    const menu = byId("capture-menu");
    menu.addEventListener("beforetoggle", () => {
      const at = byId("btn-capture").getBoundingClientRect();
      menu.style.left = `${at.left}px`;
      menu.style.top = `${at.bottom + 4}px`;
    });
    menu.addEventListener("click", (e) => {
      const button = (e.target as Element).closest<HTMLButtonElement>("button");
      if (!button) return;
      menu.hidePopover();
      if (button.dataset.mode) this.capture(button.dataset.mode as CaptureMode, Number(button.dataset.delay ?? 0));
      else if (button.id === "menu-record") this.record();
      else if (button.id === "menu-canvas") void this.newCanvas();
      else if (button.id === "menu-open") byId("file").click();
      else void this.pasteFromMenu();
    });

    byId<HTMLInputElement>("file").addEventListener("change", (e) => {
      const input = e.target as HTMLInputElement;
      const files = [...(input.files ?? [])];
      input.value = ""; // the same file can be opened again
      void this.importPictures(files);
    });
    document.addEventListener("paste", (e) => {
      if (isTyping(e.target)) return;
      void this.paste(picturesIn(e.clipboardData));
    });
    document.addEventListener("dragover", (e) => e.preventDefault());
    document.addEventListener("drop", (e) => {
      e.preventDefault();
      void this.takePictures(picturesIn(e.dataTransfer));
    });
    document.addEventListener("contextmenu", (e) => {
      if (!isTyping(e.target)) e.preventDefault();
    });
    // Ctrl+R and F5 would load the page again, in the middle of a drawing or a text. On the way down,
    // because the text box and the dialog keep their keys to themselves.
    const keepPage = (e: KeyboardEvent) => {
      const isReload = e.key === "F5" || (isCommand(e) && (e.code === "KeyR" || e.key.toLowerCase() === "r"));
      if (isReload) e.preventDefault();
    };
    document.addEventListener("keydown", keepPage, { capture: true });
    document.addEventListener("keydown", (e) => this.onKey(e));
    document.addEventListener("keyup", (e) => {
      if (e.code === "Space") this.editor.setSpace(false);
    });
    window.addEventListener("blur", () => this.editor.setSpace(false));
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => this.editor.readTheme());
  }

  private undo(): void {
    if (this.player.isOpen) this.player.undo();
    else this.editor.undo();
  }

  private redo(): void {
    if (this.player.isOpen) this.player.redo();
    else this.editor.redo();
  }

  /* ---------------------------------------------------------------- keys */

  private onKey(e: KeyboardEvent): void {
    if (this.dialog.isOpen || isTyping(e.target)) return;
    if (this.onCommandKey(e) || this.onPlainKey(e)) e.preventDefault();
  }

  private onCommandKey(e: KeyboardEvent): boolean {
    if (!isCommand(e) || e.altKey) return false;
    const { editor } = this;
    // By position for Z and Y would be wrong on other layouts, so by letter.
    const actions: Record<string, () => void> = {
      z: () => (e.shiftKey ? this.redo() : this.undo()),
      y: () => this.redo(),
      c: () => void this.copy(editor.selection),
      s: () => void this.save(),
      o: () => byId("file").click(),
      n: () => {
        // Held down, it would make one after the other.
        if (!e.repeat) void this.newCanvas();
      },
      a: () => {
        // Not what is out of sight, under all captures.
        if (!byId("strip").classList.contains("expanded")) editor.selectAll();
      },
      d: () => editor.duplicateSelected(),
      ",": () => this.dialog.open(),
      "0": () => editor.fit(),
      "1": () => editor.zoomTo(1),
      "+": () => editor.zoomBy(1.25),
      "=": () => editor.zoomBy(1.25),
      "-": () => editor.zoomBy(0.8),
    };
    const action = actions[keyOf(e)];
    action?.();
    return action !== undefined;
  }

  private onPlainKey(e: KeyboardEvent): boolean {
    if (e.ctrlKey || e.altKey || e.metaKey) return false;
    // An open menu gets them: Esc closes it, and the arrow keys don't move what is behind it.
    if (document.querySelector(":popover-open")) return false;
    const { editor } = this;
    const onButton = (e.target as Element).closest("button, input, [popover]") !== null;
    if (e.key === "Escape") {
      if (byId("strip").classList.contains("expanded")) this.expandStrip(false);
      else if (this.player.isOpen) this.player.selectAll();
      else editor.escape();
      return true;
    }
    if (this.player.isOpen) return !(onButton && e.code === "Space") && this.onPlayerKey(e);
    if (e.key === "Enter" && editor.cropSize && !onButton) {
      editor.endCrop(true);
      return true;
    }
    if (e.code === "Space" && !onButton) {
      editor.setSpace(true);
      return true;
    }
    if (e.key === "Delete" || e.key === "Backspace") {
      editor.deleteSelected();
      return true;
    }
    const step = e.shiftKey ? 10 : 1;
    const moves: Record<string, [number, number]> = {
      ArrowLeft: [-step, 0],
      ArrowRight: [step, 0],
      ArrowUp: [0, -step],
      ArrowDown: [0, step],
    };
    const move = moves[e.key];
    if (move && editor.selection.length > 0) {
      editor.nudge(...move);
      return true;
    }
    const key = keyOf(e);
    const tool = TOOLS.find((t) => t.key === key);
    if (tool) this.pickTool(tool.name);
    return tool !== undefined;
  }

  private onPlayerKey(e: KeyboardEvent): boolean {
    // Not what is out of sight, under all captures.
    if (byId("strip").classList.contains("expanded")) return false;
    const { player } = this;
    const step = e.shiftKey ? 1000 : FRAME;
    const actions: Record<string, () => void> = {
      " ": () => {
        // Held down, it would start and stop.
        if (!e.repeat) player.toggle();
      },
      arrowleft: () => player.step(-step),
      arrowright: () => player.step(step),
      home: () => player.step(-Infinity),
      end: () => player.step(Infinity),
      i: () => player.setEdge("from"),
      o: () => player.setEdge("to"),
      delete: () => player.cutOut(),
      backspace: () => player.cutOut(),
    };
    const action = actions[keyOf(e)];
    action?.();
    return action !== undefined;
  }

  private pickTool(tool: ToolName): void {
    if (!this.editor.isOpen) return;
    this.expandStrip(false);
    this.editor.setTool(tool);
  }

  /* ---------------------------------------------------------------- showing */

  private onSettings(settings: Settings, problems: ShortcutProblems): void {
    const before = this.settings;
    this.settings = settings;
    this.applyTheme();
    this.editor.readTheme();
    this.showShortcuts(problems);
    // Only then: it scrolls to the open capture.
    if (settings.capturesPosition !== before.capturesPosition || settings.showCaptures !== before.showCaptures) {
      this.showCaptures(settings.showCaptures);
    }
    if (settings.checkUpdates !== before.checkUpdates) void this.checkForUpdate();
  }

  private applyTheme(): void {
    const { theme } = this.settings;
    if (theme === "system") delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = theme;
  }

  /** The shortcuts by the menu's entries and on the empty page. */
  private showShortcuts(problems: ShortcutProblems): void {
    const works = (shortcut: string) => shortcut !== "" && !problems.unavailableShortcuts.includes(shortcut);
    for (const kbd of document.querySelectorAll<HTMLElement>("[data-shortcut]")) {
      const shortcut = this.settings[kbd.dataset.shortcut as ShortcutSetting];
      kbd.textContent = shortcutLabel(shortcut);
      kbd.hidden = !works(shortcut);
    }
    const { captureShortcut } = this.settings;
    byId("empty-key").textContent = shortcutLabel(captureShortcut);
    byId("empty-shortcut").hidden = !works(captureShortcut);
    const hint = works(captureShortcut) ? ` (${shortcutLabel(captureShortcut)} in any app)` : "";
    byId("btn-capture").title = `Capture an area, a window or a screen${hint}`;
    this.showRecording(this.isRecording);
  }

  private isRecording = false;

  /** The button that starts a recording also ends it. */
  private showRecording(on: boolean): void {
    this.isRecording = on;
    const shortcut = byId("menu-record").querySelector("kbd")!;
    const hint = shortcut.hidden ? "" : ` (${shortcut.textContent} in any app)`;
    const button = byId("btn-record");
    button.innerHTML = `${icon(on ? "stop" : "record")}<span>${on ? "Stop" : "Record"}</span>`;
    button.title = `${on ? "Stop the recording" : "Record an area, a window or a screen as a video"}${hint}`;
    button.classList.toggle("recording", on);
  }

  private expandStrip(expanded: boolean): void {
    if (expanded === byId("strip").classList.contains("expanded")) return;
    if (expanded) {
      this.editor.endTyping();
      this.player.pause();
    }
    byId("strip").classList.toggle("expanded", expanded);
    byId("btn-all").setAttribute("aria-expanded", String(expanded));
    // Both ways: where the one is scrolled to is somewhere else in the other.
    this.strip.onShown();
  }

  /**
   * Shows the captures where the user wants them, along the bottom or on the left. Hidden, they
   * leave more room for the picture. The bar with the zoom is at the bottom in any case.
   */
  private showCaptures(shown: boolean): void {
    const left = this.settings.capturesPosition === "left";
    byId("app").classList.toggle("captures-left", left);
    byId("strip").classList.toggle("collapsed", !shown);
    const button = byId("btn-row");
    button.setAttribute("aria-expanded", String(shown));
    button.setAttribute("aria-label", left ? "Captures on the left" : "Row of captures");
    button.title = `${shown ? "Hide" : "Show"} the ${left ? "captures on the left" : "row of captures"}`;
    if (shown) this.strip.onShown();
  }

  /** The window shows, or went to the tray. */
  private onShown(shown: boolean): void {
    this.isShown = shown;
    if (!shown) this.player.pause();
    this.tellVersion();
  }

  private statusTimer = 0;

  /** A short word at the bottom, for things that went as expected. */
  private say(message: string): void {
    const status = byId("status");
    status.textContent = message;
    status.classList.add("fresh");
    clearTimeout(this.statusTimer);
    this.statusTimer = window.setTimeout(() => {
      status.classList.remove("fresh");
      this.showState();
    }, 3000);
  }

  /** Brings the toolbar, the panel and the status in line with the editor. */
  private showState(): void {
    const { editor } = this;
    if (!editor || !this.strip) return;
    const { isOpen, tool } = editor;
    const { player } = this;
    const isAny = isOpen || player.isOpen;
    byId("empty").hidden = isAny || !this.strip.isEmpty;
    byId("panel").hidden = !isAny;
    byId("btn-row").hidden = this.strip.isEmpty;
    byId<HTMLButtonElement>("btn-undo").disabled = !(player.isOpen ? player : editor).canUndo;
    byId<HTMLButtonElement>("btn-redo").disabled = !(player.isOpen ? player : editor).canRedo;
    for (const id of ["btn-zoom", "btn-zoom-in", "btn-zoom-out", "btn-fit"]) byId<HTMLButtonElement>(id).disabled = !isOpen;
    const [thing, format] = player.isOpen ? ["video without what is cut out", "MP4"] : ["picture with everything on it", "PNG or JPEG"];
    for (const [id, title] of [["btn-copy", `Copy the ${thing} (Ctrl+C)`], ["btn-save", `Save as ${format} (Ctrl+S)`]] as const) {
      const button = byId<HTMLButtonElement>(id);
      button.disabled = !isAny || this.isExporting;
      button.title = local(title);
    }
    for (const button of document.querySelectorAll<HTMLButtonElement>(".tool")) {
      button.disabled = !isOpen;
      button.setAttribute("aria-pressed", String(isOpen && button.dataset.tool === tool));
    }
    byId("btn-zoom").textContent = isOpen ? `${Math.round(editor.zoom * 100)}%` : "";

    const crop = editor.cropSize;
    byId("crop-bar").hidden = !crop;
    if (crop) byId("crop-size").textContent = `${crop.w} × ${crop.h}`;
    byId("panel-recording").hidden = !player.isOpen;
    const isFresh = byId("status").classList.contains("fresh");
    if (!isOpen) {
      if (!isFresh || !isAny) byId("status").textContent = player.isOpen ? duration(player.keptLength, true) : "";
      if (player.isOpen) this.showRecordingPanel();
      return;
    }
    const { w, h } = editor.outputSize;
    if (!isFresh) byId("status").textContent = `${w} × ${h}`;
    this.showPanel();
  }

  private showRecordingPanel(): void {
    const { player } = this;
    const info = this.openId ? this.strip.info(this.openId) : undefined;
    byId("panel-info").hidden = false;
    byId("panel-style").hidden = true;
    byId("info-title").textContent = info?.title || "Recording";
    byId("info-details").textContent = info ? `${info.width} × ${info.height}, ${shortDate(info.created)}` : "";
    byId("info-hint").textContent = "Drag the two handles below the video, or press I and O while it plays. Then cut that part out, or keep only that.";
    const { from, to } = player.selection;
    byId("part-length").textContent = duration(to - from, true);
    byId<HTMLButtonElement>("btn-cut-out").disabled = !player.canCutOut;
    byId<HTMLButtonElement>("btn-keep-only").disabled = !player.canKeepOnly;
    byId<HTMLButtonElement>("btn-restore").disabled = player.cuts.length === 0;
  }

  private showPanel(): void {
    const { subject, tool } = this.editor;
    byId("panel-info").hidden = subject !== null || tool === "crop";
    byId("panel-style").hidden = subject === null && tool !== "crop";
    const { count = 0, types = [] } = subject ?? {};
    // Width and fill mean something else for each type, so a mix of them has neither.
    const type = types.length === 1 ? types[0]! : null;
    const shown = TOOLS.find((t) => t.name === (types[0] ?? tool));
    byId("panel-title").textContent = count > 1 ? `${count} selected` : (shown?.label ?? "Picture");
    byId("panel-hint").textContent = count > 1 ? "Drag one of them to move them all." : (shown?.hint ?? "");
    byId("panel-hint").hidden = count === 1;
    byId("field-item").hidden = count === 0;
    byId("field-color").hidden = !types.some(hasColor);
    byId("field-size").hidden = !type || type === "picture";
    byId("field-line-style").hidden = types.length === 0 || !types.every(hasLineStyle);
    if (byId("field-line-style").hidden) byId("line-styles").hidePopover();
    byId("field-fill").hidden = !type || !hasFill(type);
    byId("field-shadow").hidden = !types.some(hasShadow);
    if (!subject) {
      const info = this.openId ? this.strip.info(this.openId) : undefined;
      byId("info-title").textContent = info?.title || (info?.canvas ? "Canvas" : "Capture");
      byId("info-hint").textContent = info?.canvas
        ? local("Press Ctrl+V to put a picture on it, as many as you like. Then pick a tool above to draw.")
        : "Pick a tool above, or click something you drew to change it. Hold Shift to select several.";
      byId("info-details").textContent = info ? `${info.width} × ${info.height}, ${shortDate(info.created)}` : "";
      return;
    }
    const { style } = subject;
    let known = false;
    for (const swatch of byId("swatches").querySelectorAll<HTMLElement>("[data-color]")) {
      const on = swatch.dataset.color === style.color.toLowerCase();
      swatch.setAttribute("aria-pressed", String(on));
      known ||= on;
    }
    if (style.color) {
      byId<HTMLInputElement>("color-picker").value = style.color;
      this.customColor.style.setProperty("--swatch", style.color);
    }
    this.customColor.classList.toggle("on", !known && style.color !== "");
    byId<HTMLInputElement>("shadow").checked = style.shadow;
    const lineStyle = LINE_STYLES.find((s) => s.lineStyle === style.lineStyle)!;
    const lineButton = byId<HTMLButtonElement>("line-style");
    // This runs for every change, also while zooming: the picture is only drawn again when it differs.
    if (lineButton.dataset.shows !== style.lineStyle) {
      lineButton.dataset.shows = style.lineStyle;
      lineButton.innerHTML = `${lineSample(style.lineStyle, 126)}${icon("chevron")}`;
    }
    lineButton.title = lineStyle.name;
    lineButton.setAttribute("aria-label", `Line style: ${lineStyle.name}`);
    // A solid shape has no outline.
    lineButton.disabled = count < 2 && type !== null && hasFill(type) && style.fill === "solid";
    setChoice(byId("line-styles"), style.lineStyle);
    if (!type || type === "picture") return;
    const [min, max] = SIZE_RANGE[type];
    const size = byId<HTMLInputElement>("size");
    size.min = String(min);
    size.max = String(max);
    size.value = String(style.size);
    // A black box is as black as it gets.
    byId("field-size").hidden = type === "blur" && style.fill === "solid";
    byId("size-label").textContent = SIZE_LABELS[type];
    byId("size-value").textContent = String(style.size);
    setChoice(byId("fill"), style.fill);
    // Text is on a colored box or it isn't, and an area is blurred or covered.
    byId("fill").querySelector<HTMLElement>('[data-value="tint"]')!.hidden = type === "text" || type === "blur";
    byId("fill").querySelector<HTMLElement>('[data-value="none"]')!.textContent = type === "blur" ? "Blur" : "None";
    byId("fill-label").textContent = type === "text" ? "Background" : type === "blur" ? "Hide with" : "Fill";
  }
}

/** The pixels of a picture from a file or the clipboard. */
async function readPicture(file: Blob): Promise<Pixels> {
  const bitmap = await createImageBitmap(file);
  const { width, height } = bitmap;
  const ctx = new OffscreenCanvas(width, height).getContext("2d", { willReadFrequently: true })!;
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  return { width, height, data: ctx.getImageData(0, 0, width, height).data };
}

const picturesIn = (data: DataTransfer | null): File[] => [...(data?.files ?? [])].filter((f) => f.type.startsWith("image/"));

function isTyping(target: EventTarget | null): boolean {
  return target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && target.type === "text");
}
