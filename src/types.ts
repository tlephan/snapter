// Shapes shared with Rust (`src-tauri/src`): keep them in sync with the structs named here.
// The tests in Rust compare the names of the fields (`testing.rs`), but not their types.

/** `library.rs`: CaptureInfo */
export interface CaptureInfo {
  id: string;
  /** Unix milliseconds. */
  created: number;
  width: number;
  height: number;
  /** The captured window's title, or empty. */
  title: string;
  /** It started as a blank canvas: pasted pictures go onto it. */
  canvas: boolean;
  /** How long the video is, in milliseconds. Null: it is a picture. */
  duration: number | null;
  /** It isn't deleted by itself, however old it gets. */
  keep: boolean;
}

/** `config.rs`: Settings */
export interface Settings {
  theme: "system" | "light" | "dark";
  captureShortcut: string;
  screenShortcut: string;
  repeatShortcut: string;
  recordShortcut: string;
  openEditor: boolean;
  autoCopy: boolean;
  includePointer: boolean;
  /** What is in a recording: what the computer plays, the microphone, and the mouse pointer. */
  recordSound: boolean;
  recordMicrophone: boolean;
  recordPointer: boolean;
  showCaptures: boolean;
  capturesPosition: "bottom" | "left";
  closeToTray: boolean;
  launchAtStartup: boolean;
  /** Move captures older than 60 days to the Recycle Bin. */
  autoDelete: boolean;
  agentAccess: boolean;
  /** Ask GitHub once a day whether there is a new version. */
  checkUpdates: boolean;
}

export type ShortcutSetting = "captureShortcut" | "screenShortcut" | "repeatShortcut" | "recordShortcut";

/** `commands.rs`: ShortcutProblems */
export interface ShortcutProblems {
  /** Shortcuts that another app or Windows already uses. */
  unavailableShortcuts: string[];
  /** Windows opens its Snipping Tool with Print Screen. */
  printScreenTaken: boolean;
}

/** `commands.rs`: Bootstrap */
export interface Bootstrap extends ShortcutProblems {
  settings: Settings;
  tools: unknown;
  /** The newest captures, newest first. */
  captures: CaptureInfo[];
  pageSize: number;
  dataDir: string;
  version: string;
}

/** `commands.rs`: AppliedSettings */
export interface AppliedSettings extends ShortcutProblems {
  settings: Settings;
}

/** `update.rs`: Update, a version that is newer than this one */
export interface Update {
  version: string;
  /** It was found just now. */
  isNew: boolean;
}

/** `capture/mod.rs`: Mode */
export type CaptureMode = "area" | "screen" | "repeat";

/** `capture/mod.rs`: Captured, the payload of `capture:new` */
export interface Captured {
  capture: CaptureInfo;
  open: boolean;
}

/** `capture/mod.rs`: Stored, the payload of `capture:stored`. Without an id, the capture itself failed. */
export interface Stored {
  id: string;
  copied: boolean;
  error: string | null;
}

/** `agent/server.rs`: Draw, the payload of `agent:draw` */
export interface DrawRequest {
  request: number;
  id: string;
}

/** An image as RGBA bytes, top row first. */
export interface Pixels {
  width: number;
  height: number;
  data: Uint8ClampedArray<ArrayBuffer>;
}
