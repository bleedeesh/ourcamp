import assert from "node:assert/strict";
import { test } from "node:test";

import { megabytes, updateLine, type UpdateStatus } from "./update.ts";

const offered: UpdateStatus = {
  available: { version: "0.2.0", notes: "Что нового", size: 88 * 1024 * 1024 },
  progress: null,
  installing: false,
  error: null,
};

test("nothing new is no line", () => {
  assert.equal(updateLine({ ...offered, available: null }, "client"), null);
});

test("an offer says the version and its size, and the server warns of the restart", () => {
  assert.deepEqual(updateLine(offered, "client"), { text: "Доступна версия 0.2.0 (88 МБ).", action: "Обновить" });
  const server = updateLine(offered, "server");
  assert.match(server!.text, /перезапустит сервер/);
  assert.equal(server!.action, "Обновить");
});

test("a download counts its percent, and an install has no button", () => {
  assert.deepEqual(updateLine({ ...offered, progress: 0.426 }, "client"), {
    text: "Скачивается версия 0.2.0: 42 %",
    action: null,
  });
  assert.deepEqual(updateLine({ ...offered, installing: true }, "client"), {
    text: "Устанавливается версия 0.2.0…",
    action: null,
  });
});

test("a failure is said as it is and can be tried again", () => {
  assert.deepEqual(updateLine({ ...offered, error: "Подпись не сходится" }, "client"), {
    text: "Подпись не сходится",
    action: "Повторить",
  });
});

test("sizes are in megabytes, the Russian way", () => {
  assert.equal(megabytes(88 * 1024 * 1024), "88 МБ");
  assert.equal(megabytes(1.5 * 1024 * 1024), "1,5 МБ");
});
