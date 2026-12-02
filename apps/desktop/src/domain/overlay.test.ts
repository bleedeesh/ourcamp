import assert from "node:assert/strict";
import { test } from "node:test";
import type { CampState } from "../engine/camp-api.ts";
import type { ParticipantsUpdate } from "../engine/engine.ts";
import { fitRows, overlayPeople, ownSpeaking, sendingText, signalBars, signalText } from "./overlay.ts";

const room: ParticipantsUpdate = {
  selfId: "me",
  members: [
    { userId: "anya", name: "anya-room", micMuted: false },
    { userId: "vera", name: "Вера", micMuted: true },
  ],
};
const state = {
  members: [
    { userId: "me", name: "Дима", role: "admin", avatar: null },
    { userId: "anya", name: "Аня", role: "member", avatar: "abc" },
  ],
} as unknown as CampState;
const talking = (userId: string) => ({ userId, levelDb: -20, speaking: true });

test("you come first, then the room's order, with names from the camp", () => {
  const rows = overlayPeople(room, [], state, { micMuted: false, deafened: false });
  assert.deepEqual(
    rows.map((r) => [r.person.id, r.person.name, r.self]),
    [
      ["me", "Дима", true],
      ["anya", "Аня", false],
      ["vera", "Вера", false],
    ],
  );
  assert.equal(rows[1]?.person.avatar, "abc");
});

test("not in a channel, nobody is shown", () => {
  assert.deepEqual(overlayPeople(null, [], state, { micMuted: false, deafened: false }), []);
});

test("a ring only for those the others can hear", () => {
  const levels = [talking("me"), talking("anya"), talking("vera")];
  const open = overlayPeople(room, levels, state, { micMuted: false, deafened: false });
  assert.deepEqual(open.map((r) => r.speaking), [true, true, false]);
  const muted = overlayPeople(room, levels, state, { micMuted: true, deafened: false });
  assert.equal(muted[0]?.speaking, false);
  assert.equal(muted[0]?.micMuted, true);
});

test("your microphone lights up only while the others hear you", () => {
  const open = { micMuted: false, deafened: false };
  assert.equal(ownSpeaking(room, [talking("me")], open), true);
  assert.equal(ownSpeaking(room, [talking("anya")], open), false);
  assert.equal(ownSpeaking(room, [talking("me")], { micMuted: true, deafened: false }), false);
  assert.equal(ownSpeaking(null, [talking("me")], open), false);
});

test("rows past the limit become +N, never +1", () => {
  const rows = (n: number) => Array.from({ length: n }, (_, i) => i);
  assert.deepEqual(fitRows(rows(8), 8), { shown: rows(8), more: 0 });
  const nine = fitRows(rows(9), 8);
  assert.equal(nine.shown.length, 7);
  assert.equal(nine.more, 2);
});

test("the stream's numbers, and a start without them yet", () => {
  assert.equal(sendingText({ height: 1440, fps: 59 }), "1440p · 59 fps");
  assert.equal(sendingText(null), "Запуск…");
});

test("bars and words for the connection", () => {
  assert.equal(signalBars({ quality: "excellent", rttMs: 20, reconnecting: false }), 3);
  assert.equal(signalBars({ quality: "poor", rttMs: null, reconnecting: false }), 1);
  assert.equal(signalBars({ quality: "good", rttMs: 20, reconnecting: true }), 0);
  assert.equal(signalBars(null), 0);
  assert.equal(signalText({ quality: "good", rttMs: 41, reconnecting: false }), "Связь: хорошая, 41 мс");
  assert.equal(signalText({ quality: "good", rttMs: 41, reconnecting: true }), "Связь: переподключение");
});
