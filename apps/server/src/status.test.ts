import assert from "node:assert/strict";
import { test } from "node:test";

import {
  crowd,
  demoStreamLimit,
  headline,
  loadLine,
  nameProblem,
  plural,
  rate,
  STARTING,
  streamLimitText,
  UPLOAD_CHOICES,
  uploadEntries,
  voice,
  type Load,
  type Member,
} from "./status.ts";

const UNSET: Load = { streams: 0, sentKbps: null, receivedKbps: null, uploadMbps: null, streamLimit: 2, uploadTight: false };

const member = (name: string, campfire: string | null = null): Member => ({
  userId: name,
  name,
  role: "member",
  campfire,
  campfireId: campfire,
  micMuted: false,
  silenced: false,
  avatar: null,
});

test("headline follows the phase", () => {
  assert.equal(headline(STARTING), "Сервер запускается…");
  assert.equal(headline({ ...STARTING, phase: { kind: "running" } }), "Сервер работает");
  assert.equal(headline({ ...STARTING, phase: { kind: "failed", message: "x" } }), "Сервер не запустился");
});

test("crowd counts people and who sits at a campfire", () => {
  assert.equal(crowd([]), "Пока никого — отправьте друзьям ссылку");
  assert.equal(crowd([member("Дима")]), "1 человек на сервере");
  assert.equal(crowd([member("Дима", "Лобби"), member("Лена")]), "2 человека на сервере · 1 в голосе");
});

test("voice shows a LiveKit restart", () => {
  const running = { ...STARTING, phase: { kind: "running" } as const };
  assert.equal(voice({ ...running, livekitPid: 42 }), "Голос: работает (LiveKit, pid 42)");
  assert.equal(voice(running), "Голос: перезапускается…");
  assert.equal(voice(STARTING), "Голос: —");
});

test("plural covers the teens", () => {
  const p = (n: number) => plural(n, "человек", "человека", "человек");
  assert.deepEqual([1, 2, 5, 11, 12, 21, 22, 25, 111].map(p), [
    "человек",
    "человека",
    "человек",
    "человек",
    "человек",
    "человек",
    "человека",
    "человек",
    "человек",
  ]);
});

test("names are checked like the camp checks them", () => {
  assert.equal(nameProblem("   ", 32), "Введите название");
  assert.equal(nameProblem("  Кооп  ", 32), null, "trimmed first");
  assert.equal(nameProblem("я".repeat(32), 32), null, "characters, not bytes");
  assert.equal(nameProblem("я".repeat(33), 32), "Не длиннее 32 символов");
});

test("rates read as kbit/s, then Mbit/s with a decimal comma", () => {
  assert.equal(rate(0), "0 кбит/с");
  assert.equal(rate(640), "640 кбит/с");
  assert.equal(rate(1240), "1,2 Мбит/с");
  assert.equal(rate(12_500), "12,5 Мбит/с");
});

test("the load line says what is known and nothing else", () => {
  assert.equal(loadLine(null), null, "not running");
  assert.equal(loadLine({ ...UNSET, streams: 0, sentKbps: null, receivedKbps: null }), null, "nothing measured, no streams");
  assert.equal(loadLine({ ...UNSET, streams: 0, sentKbps: 72, receivedKbps: 64 }), "Отдаёт 72 кбит/с · принимает 64 кбит/с");
  assert.equal(
    loadLine({ ...UNSET, streams: 2, sentKbps: 3100, receivedKbps: 900 }),
    "Отдаёт 3,1 Мбит/с · принимает 900 кбит/с · 2 стрима",
  );
  assert.equal(loadLine({ ...UNSET, streams: 1, sentKbps: null, receivedKbps: null }), "1 стрим", "an outside LiveKit");
});

test("the demo counts the stream limit as the camp does (oc_proto::stream_limit)", () => {
  assert.deepEqual(
    UPLOAD_CHOICES.map((mbps) => demoStreamLimit(mbps)),
    [1, 1, 1, 1, 2, 3, 6, 10],
  );
  assert.equal(demoStreamLimit(null), 2);
});

test("the upload list starts with not given, and the text says what it allows", () => {
  assert.deepEqual(uploadEntries().slice(0, 2), [
    { value: "unset", label: "Не указано" },
    { value: "10", label: "10 Мбит/с" },
  ]);
  assert.match(streamLimitText(UNSET), /^Сейчас до 2 стримов сразу\. Укажите скорость/);
  assert.match(
    streamLimitText({ ...UNSET, uploadMbps: 300, streamLimit: 3 }),
    /^300 Мбит\/с: до 3 стримов сразу, голосу оставлено 8 Мбит\/с\./,
  );
  assert.match(streamLimitText({ ...UNSET, uploadMbps: 20, streamLimit: 1 }), /до 1 стрима сразу/);
});
