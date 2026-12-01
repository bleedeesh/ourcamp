import { test } from "node:test";
import assert from "node:assert/strict";
import { linkView } from "./link.ts";

test("the panel shows the ping; the quality is in the bars and the tooltip", () => {
  assert.deepEqual(linkView({ quality: "excellent", rttMs: 10, reconnecting: false }), {
    text: "10 ms",
    quality: "Отличная связь",
    bars: 3,
    tone: "good",
  });
  assert.equal(linkView({ quality: "poor", rttMs: 180, reconnecting: false }).tone, "weak");
  assert.equal(linkView({ quality: "excellent", rttMs: 0, reconnecting: false }).text, "<1 ms", "a LAN server");
  assert.deepEqual(linkView({ quality: "lost", rttMs: 300, reconnecting: false }), {
    text: "Нет связи",
    quality: "Связь потеряна",
    bars: 0,
    tone: "bad",
  });
});

test("bars stay grey until measured and while the server is out of reach", () => {
  assert.deepEqual(linkView(null), { text: "Подключение…", quality: "Связь проверяется", bars: 0, tone: "pending" });
  const unmeasured = linkView({ quality: "excellent", rttMs: null, reconnecting: false });
  assert.equal(unmeasured.tone, "pending", "LiveKit's rating alone is no measurement yet");
  assert.equal(unmeasured.text, "Подключение…");
  const offline = linkView({ quality: "excellent", rttMs: 12, reconnecting: false }, false);
  assert.equal(offline.tone, "pending");
  assert.equal(offline.quality, "Нет связи с сервером");
});

test("a dropped connection says it is coming back, whatever was measured before", () => {
  const view = linkView({ quality: "lost", rttMs: 40, reconnecting: true });
  assert.deepEqual(view, { text: "Переподключение…", quality: "Связь прервалась — восстанавливаем", bars: 0, tone: "weak" });
  assert.equal(linkView({ quality: "excellent", rttMs: null, reconnecting: true }).text, "Переподключение…", "before the first ping too");
  assert.equal(linkView({ quality: "good", rttMs: 30, reconnecting: true }, false).text, "Переподключение…", "and with the camp out of reach");
});
