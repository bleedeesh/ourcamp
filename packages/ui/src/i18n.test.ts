import assert from "node:assert/strict";
import { test } from "node:test";

import { lang, onLangChange, plural, setLang, systemLang, tr } from "./i18n.ts";

test("texts follow the language, and a switch is heard once", () => {
  setLang("ru");
  let heard = 0;
  const off = onLangChange(() => heard++);
  assert.equal(tr("Открыть", "Open"), "Открыть");
  setLang("en");
  setLang("en");
  assert.equal(lang(), "en");
  assert.equal(tr("Открыть", "Open"), "Open");
  assert.equal(heard, 1);
  off();
  setLang("ru");
  assert.equal(heard, 1);
});

test("plurals follow each language's rules", () => {
  const forms = [["стрим", "стрима", "стримов"], ["stream", "streams"]] as const;
  setLang("ru");
  assert.deepEqual(
    [1, 2, 5, 11, 14, 21, 22, 25, 111].map((n) => plural(n, ...forms)),
    ["стрим", "стрима", "стримов", "стримов", "стримов", "стрим", "стрима", "стримов", "стримов"],
  );
  setLang("en");
  assert.deepEqual([0, 1, 2, 21].map((n) => plural(n, ...forms)), ["streams", "stream", "streams", "streams"]);
  setLang("ru");
});

test("a Russian system gets Russian, any other English", () => {
  assert.equal(systemLang("ru-RU"), "ru");
  assert.equal(systemLang("ru"), "ru");
  assert.equal(systemLang("en-US"), "en");
  assert.equal(systemLang("kk-KZ"), "en");
  assert.equal(systemLang(undefined), "en");
});
