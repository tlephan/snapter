import { invoke } from "@tauri-apps/api/core";
import { onMac } from "./platform";
import type { AppliedSettings, Bootstrap, CaptureInfo, CaptureMode, Pixels, Settings, Update } from "./types";

/** Sends an image as raw bytes, with its size in headers (`image_of` in `commands.rs`). */
function sendImage<T>(command: string, image: Pixels, id = ""): Promise<T> {
  const bytes = new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength);
  return invoke<T>(command, bytes, {
    headers: { "x-width": String(image.width), "x-height": String(image.height), "x-id": id },
  });
}

/** Typed wrappers around the Rust commands in `src-tauri/src/commands.rs`. */
export const api = {
  bootstrap: () => invoke<Bootstrap>("bootstrap"),
  capture: (mode: CaptureMode, delaySeconds = 0) => invoke<void>("capture", { mode, delaySeconds }),
  /** Starts a recording, or ends the one there is. */
  recordVideo: () => invoke<void>("record_video"),
  listCaptures: (before: string) => invoke<CaptureInfo[]>("list_captures", { before }),
  /** With `peek`, the capture that is open stays the open one. */
  loadImage: async (id: string, peek = false): Promise<Pixels> => {
    const buffer = await invoke<ArrayBuffer>("load_image", { id, peek });
    const [width, height] = new Uint32Array(buffer, 0, 2);
    return { width: width!, height: height!, data: new Uint8ClampedArray(buffer, 8) };
  },
  loadEdits: (id: string) => invoke<string | null>("load_edits", { id }),
  saveEdits: (id: string, json: string) => invoke<void>("save_edits", { id, json }),
  saveThumb: (id: string, image: Pixels) => sendImage<void>("save_thumb", image, id),
  /** The ids of the captures that are old enough to be deleted by themselves, oldest first. */
  oldCaptures: () => invoke<string[]>("old_captures"),
  deleteCapture: (id: string) => invoke<void>("delete_capture", { id }),
  /** Keeps a capture however old it gets, or no longer. */
  keepCapture: (id: string, keep: boolean) => invoke<void>("keep_capture", { id, keep }),
  /** Tells which capture is open in the editor, for AI agents. Null: none. */
  captureOpened: (id: string | null) => invoke<void>("capture_opened", { id }),
  importImage: (image: Pixels) => sendImage<CaptureInfo>("import_image", image),
  newCanvas: () => invoke<CaptureInfo>("new_canvas"),
  /** Keeps a picture for a canvas. Returns the name of its file. */
  addPicture: (id: string, image: Pixels) => sendImage<string>("add_picture", image, id),
  loadPicture: async (id: string, name: string): Promise<ImageBitmap> => {
    const png = await invoke<ArrayBuffer>("load_picture", { id, name });
    return createImageBitmap(new Blob([png], { type: "image/png" }));
  },
  /** Returns what `clipboardCount` says until something else is copied. */
  copyImage: (image: Pixels) => sendImage<number>("copy_image", image),
  /** Changes whenever something is copied, in any app. */
  clipboardCount: () => invoke<number>("clipboard_count"),
  saveImage: (id: string, image: Pixels) => sendImage<string | null>("save_image", image, id),
  /** `keep` are the parts to save, in milliseconds. Without any, all of it is. */
  copyRecording: (id: string, keep: [number, number][]) => invoke<void>("copy_recording", { id, keep }),
  saveRecording: (id: string, keep: [number, number][]) => invoke<string | null>("save_recording", { id, keep }),
  showSavedFile: () => invoke<void>("show_saved_file"),
  openDataDir: () => invoke<void>("open_data_dir"),
  openKeyboardSettings: () => invoke<void>("open_keyboard_settings"),
  /** The version that is newer than this one, if any. GitHub is asked once a day at most. */
  checkForUpdate: () => invoke<Update | null>("check_for_update"),
  openDownloadPage: () => invoke<void>("open_download_page"),
  saveSettings: (settings: Settings) => invoke<AppliedSettings>("save_settings", { settings }),
  pauseShortcuts: (paused: boolean) => invoke<void>("pause_shortcuts", { paused }),
  saveTools: (tools: unknown) => invoke<void>("save_tools", { tools }),
  appReady: () => invoke<void>("app_ready"),
  showWindow: () => invoke<void>("show_window"),
  /** The answers to `agent:draw`. */
  drawn: (request: number, image: Pixels) => sendImage<void>("drawn", image, String(request)),
  notDrawn: (request: number, error: string) => invoke<void>("not_drawn", { request, error }),
  quitRequestReceived: () => invoke<void>("quit_request_received"),
  quitApp: () => invoke<void>("quit_app"),
  log: (level: "error" | "warn" | "info", message: string) =>
    invoke<void>("log_frontend", { level, message }).catch(() => undefined),
};

/** The app's own scheme, the way each system's web view has it. */
const served = (path: string): string => (onMac() ? "capture://localhost/" : "http://capture.localhost/") + path;

/** Where a capture's preview is served from (`preview` in `lib.rs`). `version` makes it load again. */
export function previewUrl(id: string, version: number): string {
  return served(`${id}?v=${version}`);
}

/** Where a recording is served from (`video` in `lib.rs`). */
export const videoUrl = (id: string): string => served(`video/${id}`);

/** Commands reject with the Rust error rendered as a string. */
export function errorText(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}
