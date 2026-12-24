import "./styles.css";
import { api } from "./api";
import { App } from "./app";
import { hydrateIcons } from "./icons";

window.addEventListener("error", (e) => {
  void api.log("error", `${e.message} (${e.filename}:${e.lineno}:${e.colno})`);
});
window.addEventListener("unhandledrejection", (e) => {
  const reason = e.reason instanceof Error ? `${e.reason.message}\n${e.reason.stack ?? ""}` : String(e.reason);
  void api.log("error", `unhandled rejection: ${reason}`);
});

hydrateIcons();
void new App().start();
