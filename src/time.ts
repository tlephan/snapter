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
