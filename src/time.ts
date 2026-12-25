/** "15:30" today, "Yesterday 15:30", "Dec 3, 15:30", and with the year if it isn't this one. */
export function shortDate(ms: number, now = new Date()): string {
  const date = new Date(ms);
  const time = date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  // Rounded: a day is an hour longer or shorter when the clocks change.
  const days = Math.round((midnight(now) - midnight(date)) / 86_400_000);
  if (days === 0) return time;
  if (days === 1) return `Yesterday ${time}`;
  const year = date.getFullYear() === now.getFullYear() ? undefined : ("numeric" as const);
  return `${date.toLocaleDateString([], { month: "short", day: "numeric", year })}, ${time}`;
}

/** "0:07", "12:30" or "1:02:03", and with `tenths` "0:07.4". */
export function duration(ms: number, tenths = false): string {
  // In whole tenths, so that 59.96 seconds aren't "0:60.0".
  const all = Math.floor(ms / 100 + 1e-6);
  const seconds = Math.floor(all / 10);
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const two = (n: number) => String(n).padStart(2, "0");
  return `${h > 0 ? `${h}:${two(m)}` : m}:${two(s)}${tenths ? `.${all % 10}` : ""}`;
}
