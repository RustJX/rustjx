// Split a Cache-Control list only at commas outside a quoted-string.
export function cacheDirectives(value: string) {
  const directives: string[] = [];
  let start = 0;
  let quoted = false;
  for (let i = 0; i < value.length; i++) {
    const char = value[i];
    if (quoted && char === "\\") i++;
    else if (char === '"') quoted = !quoted;
    else if (!quoted && char === ",") {
      directives.push(value.slice(start, i).trim().toLowerCase());
      start = i + 1;
    }
  }
  if (quoted) return ["no-store"];
  directives.push(value.slice(start).trim().toLowerCase());
  return directives;
}

const months = "jan feb mar apr may jun jul aug sep oct nov dec".split(" ");
const weekdays = "sunday monday tuesday wednesday thursday friday saturday".split(" ");

// HTTP-date allows IMF-fixdate and two historical wire formats. Date.parse also
// accepts other formats and normalizes impossible dates, which can grant freshness.
export function httpDate(value: string | null, now: number): number {
  if (!value) return NaN;
  const imf = /^(\w{3}), (\d{2}) (\w{3}) (\d{4}) (\d{2}:\d{2}:\d{2}) GMT$/i;
  const rfc850 = /^(\w+), (\d{2})-(\w{3})-(\d{2}) (\d{2}:\d{2}:\d{2}) GMT$/i;
  const asc = /^(\w{3}) (\w{3}) ( [1-9]|\d{2}) (\d{2}:\d{2}:\d{2}) (\d{4})$/;
  let match = imf.exec(value) ?? rfc850.exec(value);
  let weekday, day, month, year, time;
  if (match) [, weekday, day, month, year, time] = match;
  else {
    match = asc.exec(value);
    if (!match) return NaN;
    [, weekday, month, day, time, year] = match;
  }
  const shortYear = year.length === 2;
  const limit = new Date(now);
  limit.setUTCFullYear(limit.getUTCFullYear() + 50);
  let fullYear = Number(year);
  if (shortYear) fullYear += Math.floor(limit.getUTCFullYear() / 100) * 100;
  const [hours, minutes, seconds] = time.split(":").map(Number);
  const monthIndex = months.indexOf(month.toLowerCase());
  if (monthIndex < 0 || hours > 23 || minutes > 59 || seconds > 60) return NaN;
  const date = new Date(0);
  date.setUTCFullYear(fullYear, monthIndex, Number(day));
  date.setUTCHours(hours, minutes, Math.min(59, seconds));
  if (shortYear && date.getTime() > limit.getTime()) date.setUTCFullYear(fullYear - 100, monthIndex, Number(day));
  const expected = weekdays[date.getUTCDay()];
  if (date.getUTCDate() !== Number(day) || weekday.toLowerCase() !== (shortYear ? expected : expected.slice(0, 3))) return NaN;
  return date.getTime();
}
