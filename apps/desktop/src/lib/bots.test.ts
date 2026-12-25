import { expect, it } from "vitest";
import { type When, askedBy, scheduleOf, until, whenOf, whenText } from "./bots";

it("writes a schedule and reads the same one back", () => {
  const all: When[] = [
    { every: "hour" },
    { every: "day", at: "09:30" },
    { every: "weekday", at: "18:05" },
    { every: "week", at: "07:00", day: 3 },
    { every: "call" },
    { every: "mail", search: "" },
    { every: "mail", search: "from:ann is:unread" },
    { every: "event", minutes: 15 },
    { every: "other", text: "*/10 8-18 * * *" },
  ];
  for (const w of all) expect(whenOf(scheduleOf(w))).toEqual(w);
  expect(scheduleOf({ every: "weekday", at: "09:00" })).toBe("0 9 * * 1-5");
});

it("says when in words", () => {
  expect(whenText("0 9 * * 1-5")).toBe("Weekdays at 09:00");
  // Both 0 and 7 are Sunday.
  expect(whenText("15 8 * * 7")).toBe("Sundays at 08:15");
  expect(whenText("webhook")).toBe("When its webhook is called");
  expect(whenText("Mail: from:ann")).toBe("When mail comes: from:ann");
  expect(whenText("event")).toBe("10 min before an event");
  expect(whenText("RRULE:FREQ=MONTHLY")).toBe("RRULE:FREQ=MONTHLY");
});

it("counts down to the next time", () => {
  const now = Date.parse("2026-01-01T00:00:00Z");
  expect(until("2026-01-01T00:00:20Z", now)).toBe("now");
  expect(until("2026-01-01T00:40:00Z", now)).toBe("in 40 min");
  expect(until("2026-01-03T00:00:00Z", now)).toBe("in 2 d");
  expect(until(null, now)).toBe("");
});

it("names who asked", () => {
  expect(askedBy({ by: "owner" })).toBe("You");
  expect(askedBy({ by: "bot", who: "triage" })).toBe("@triage");
  expect(askedBy({ by: "person", who: "slack:U1" })).toBe("slack:U1");
});
