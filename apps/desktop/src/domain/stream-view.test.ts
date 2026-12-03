import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEFAULT_STREAM_VOLUME,
  physicalRect,
  mbitText,
  qualityText,
  readStreamVolume,
  saveStreamVolume,
  viewersText,
  waitingText,
  watcherGroup,
  type ViewStatus,
  streamerOf,
} from "./stream-view.ts";
import type { CampState } from "../engine/camp-api.ts";

const live: ViewStatus = { live: true, height: 1080, fps: 60, kbps: 0, watchers: ["me", "anya", "vera"], sound: true };
const off: ViewStatus = { live: false, height: 0, fps: 0, kbps: 0, watchers: ["me"], sound: false };

test("the volume of streams is remembered, and a bad memory gives the default", () => {
  const stored = new Map<string, string>();
  const storage = { getItem: (k: string) => stored.get(k) ?? null, setItem: (k: string, v: string) => void stored.set(k, v) };
  assert.equal(readStreamVolume(storage), DEFAULT_STREAM_VOLUME);
  saveStreamVolume(storage, 35);
  assert.equal(readStreamVolume(storage), 35);
  saveStreamVolume(storage, 0);
  assert.equal(readStreamVolume(storage), 0, "silence is a real choice");
  stored.set("ourcamp.streamVolume", "громко");
  assert.equal(readStreamVolume(storage), DEFAULT_STREAM_VOLUME);
  saveStreamVolume(storage, 200);
  assert.equal(readStreamVolume(storage), 200, "louder than the stream itself");
  stored.set("ourcamp.streamVolume", "900");
  assert.equal(readStreamVolume(storage), DEFAULT_STREAM_VOLUME);
  const broken = {
    getItem: () => {
      throw new Error("denied");
    },
    setItem: () => {
      throw new Error("denied");
    },
  };
  assert.equal(readStreamVolume(broken), DEFAULT_STREAM_VOLUME);
  saveStreamVolume(broken, 10);
});

test("the quality shows only while there is a picture", () => {
  assert.equal(qualityText(live), "1080p · 60 fps");
  assert.equal(qualityText(off), "");
  assert.equal(qualityText({ ...live, kbps: 24_480 }), "1080p · 60 fps · 24 Мбит/с");
  assert.equal(qualityText({ ...off, kbps: 24_480 }), "", "nothing before a picture");
});

test("the bitrate reads in megabits, with a decimal below ten", () => {
  assert.equal(mbitText(31_480), "31 Мбит/с");
  assert.equal(mbitText(2_460), "2,5 Мбит/с");
  assert.equal(mbitText(800), "800 кбит/с");
});

test("the group shows five faces, or four and how many more", () => {
  const ids = (n: number) => Array.from({ length: n }, (_, i) => `u${i}`);
  const three = watcherGroup(null, ids(3));
  assert.deepEqual(three.faces.map((f) => f.id), ["u0", "u1", "u2"]);
  assert.equal(three.more, 0);
  assert.equal(watcherGroup(null, ids(5)).faces.length, 5);
  const nine = watcherGroup(null, ids(9));
  assert.equal(nine.faces.length, 4);
  assert.equal(nine.more, 5);
});

test("a viewer in the snapshot has their name and avatar, a stranger a placeholder", () => {
  const state = {
    members: [{ userId: "anya", name: "Аня", role: "member", avatar: "abc" }],
  } as unknown as CampState;
  const [anya, stranger] = watcherGroup(state, ["anya", "gone"]).faces;
  assert.equal(anya?.name, "Аня");
  assert.equal(anya?.avatar, "abc");
  assert.equal(stranger?.name, "Участник");
  assert.equal(stranger?.avatar, null);
});

test("the verb agrees with the number of viewers", () => {
  assert.equal(viewersText(1), "1 смотрит");
  assert.equal(viewersText(2), "2 смотрят");
  assert.equal(viewersText(5), "5 смотрят");
  assert.equal(viewersText(11), "11 смотрят");
  assert.equal(viewersText(21), "21 смотрит");
  assert.equal(viewersText(111), "111 смотрят");
});

test("without a picture the page says why", () => {
  assert.equal(waitingText(off, false), "Подключаемся к стриму…");
  assert.equal(waitingText(off, true), "Стрим закончился");
  assert.equal(waitingText(live, true), "");
});

test("the rectangle comes out in the window's pixels, without gaps at a fractional scale", () => {
  assert.deepEqual(physicalRect({ left: 0, top: 36, width: 960, height: 520 }, 1), { x: 0, y: 36, width: 960, height: 520 });
  assert.deepEqual(physicalRect({ left: 0, top: 36, width: 960, height: 520 }, 1.25), { x: 0, y: 45, width: 1200, height: 650 });
  // 36.5 × 1.5 = 54.75 → 55; the bottom edge 556.5 × 1.5 = 834.75 → 835.
  assert.deepEqual(physicalRect({ left: 0, top: 36.5, width: 100, height: 520 }, 1.5), { x: 0, y: 55, width: 150, height: 780 });
});

test("the streamer on the panel comes from the camp's snapshot", () => {
  const state = {
    name: "Лагерь",
    channels: [],
    members: [
      { userId: "lena", name: "Елена", role: "member", silenced: false, avatar: "abc" },
      { userId: "max", name: "Макс", role: "member", silenced: false },
    ],
    presence: [],
  } as const satisfies CampState;
  const lena = streamerOf(state, "lena", "Лена");
  assert.equal(lena.name, "Елена", "the name as it is now");
  assert.equal(lena.avatar, "abc");
  assert.equal(streamerOf(state, "max", "Макс").avatar, null);
  assert.deepEqual(
    [streamerOf(null, "lena", "Лена").name, streamerOf(null, "lena", "Лена").avatar],
    ["Лена", null],
    "no snapshot yet",
  );
  assert.equal(streamerOf(state, "gone", "Ушёл").name, "Ушёл");
});
