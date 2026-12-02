import { test } from "node:test";
import assert from "node:assert/strict";
import { FakeEngine, MemoryStorage } from "./test-support.ts";
import type { Camp } from "./types.ts";
import { REJOIN_PAUSES_MS, VoiceController } from "./voice.ts";
import { VolumeBook } from "./volume.ts";

const member = (id: string) => ({
  id,
  name: id,
  color: "#888",
  micMuted: false,
  deafened: false,
  silenced: false,
  role: "member" as const,
  streaming: false,
  avatar: null,
});

const camp: Camp = {
  id: "vk",
  name: "Вечерний кооп",
  short: "ВК",
  color: "#8E44AD",
  channels: [
    { id: "lobby", name: "Лобби", afk: false, closed: false, memberIds: ["artem", "lena"] },
    { id: "afk", name: "AFK", afk: true, closed: false, memberIds: [] },
  ],
  members: { artem: member("artem"), lena: member("lena"), me: member("me") },
};

function setup() {
  const engine = new FakeEngine();
  const storage = new MemoryStorage();
  const volumes = new VolumeBook(storage);
  const voice = new VoiceController(engine, volumes, camp, "me");
  voice.start();
  return { engine, volumes, voice, storage };
}

test("joining passes saved volumes of present members to the engine", async () => {
  const { engine, volumes, voice } = setup();
  volumes.setVolume("lena", 150);
  await voice.join("lobby");
  assert.equal(voice.store.get().channelId, "lobby");
  assert.deepEqual(engine.joined?.members, [
    { userId: "artem", volume: 100, muted: false, micMuted: false },
    { userId: "lena", volume: 150, muted: false, micMuted: false },
  ]);
});

test("a silenced member's mic button does nothing: the camp forbade speaking", async () => {
  const { engine, voice } = setup();
  voice.applyCampState({
    name: camp.name,
    channels: [{ id: "lobby", name: "Лобби", kind: "voice", afk: false }],
    members: [{ userId: "me", name: "me", role: "member", silenced: true }],
    presence: [],
  });
  assert.equal(voice.silenced(), true);
  await voice.toggleMic();
  assert.equal(voice.store.get().micMuted, false);
  assert.deepEqual(engine.calls, []);
});

test("failed join rolls back and reports the error", async () => {
  const { engine, voice } = setup();
  engine.failNext = true;
  await voice.join("lobby");
  assert.equal(voice.store.get().channelId, null);
  assert.equal(voice.store.get().error, "device lost");
});

test("rejoining the same channel is a no-op; leave clears speakers", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  await voice.join("lobby");
  engine.emit([{ userId: "lena", levelDb: -20, speaking: true }]);
  await voice.leave();
  assert.deepEqual(engine.calls, ["join:lobby", "leave"]);
  assert.deepEqual(voice.store.get().speaking, {});
});

test("deafen mutes the mic and undeafen restores the previous mic state", async () => {
  const { engine, voice } = setup();
  await voice.toggleDeafen();
  assert.equal(voice.store.get().micMuted, true);
  await voice.toggleDeafen();
  assert.equal(voice.store.get().micMuted, false, "mic was on before deafening");

  await voice.toggleMic(); // mute
  await voice.toggleDeafen();
  await voice.toggleDeafen();
  assert.equal(voice.store.get().micMuted, true, "mic was off before deafening");
  assert.ok(engine.calls.includes("deaf:true"));
});

test("the mute key does what the button does, until the controller is gone (ADR-0105)", async () => {
  const { engine, voice } = setup();
  engine.pressMuteKey();
  assert.equal(voice.store.get().micMuted, true);
  await Promise.resolve();
  assert.ok(engine.calls.includes("mic:true"));
  engine.pressMuteKey();
  assert.equal(voice.store.get().micMuted, false);
  voice.dispose();
  engine.pressMuteKey();
  assert.equal(voice.store.get().micMuted, false, "no one listens any more");
});

test("unmuting while deafened undeafens too", async () => {
  const { voice } = setup();
  await voice.toggleDeafen();
  await voice.toggleMic();
  assert.equal(voice.store.get().deafened, false);
  assert.equal(voice.store.get().micMuted, false);
});

test("volume changes are clamped, persisted and sent to the engine", async () => {
  const { engine, voice, storage } = setup();
  await voice.setVolume("lena", 250);
  assert.deepEqual(voice.prefsOf("lena"), { volume: 200, muted: false });
  assert.ok(engine.calls.includes("volume:lena:200"));
  assert.match(storage.getItem("ourcamp.volumes.v1") ?? "", /"lena"/);
});

test("local mute toggles and keeps the volume", async () => {
  const { engine, voice } = setup();
  await voice.setVolume("artem", 60);
  await voice.toggleLocalMute("artem");
  assert.deepEqual(voice.prefsOf("artem"), { volume: 60, muted: true });
  await voice.toggleLocalMute("artem");
  assert.deepEqual(voice.prefsOf("artem"), { volume: 60, muted: false });
  assert.deepEqual(engine.calls.slice(-2), ["localMute:artem:true", "localMute:artem:false"]);
});

test("speaking updates only touch the store when the speaker set changes", () => {
  const { engine, voice } = setup();
  let renders = 0;
  voice.store.subscribe(() => renders++);
  engine.emit([{ userId: "lena", levelDb: -20, speaking: true }]);
  engine.emit([{ userId: "lena", levelDb: -18, speaking: true }]);
  engine.emit([{ userId: "lena", levelDb: -60, speaking: false }]);
  assert.equal(renders, 2);
  assert.deepEqual(voice.store.get().speaking, {});
});

test("the room's member list replaces the channel's and adopts the room's self id", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  engine.announce({
    selfId: "me",
    members: [
      { userId: "lena", name: "lena", micMuted: true },
      { userId: "zhenya", name: "Женя", micMuted: false },
    ],
  });
  const { camp, selfId } = voice.store.get();
  assert.deepEqual(camp.channels[0]?.memberIds, ["lena", "zhenya"]);
  assert.equal(camp.members["lena"]?.micMuted, true);
  assert.equal(camp.members["zhenya"]?.name, "Женя");
  assert.equal(selfId, "me");

  engine.announce({ selfId: "artem", members: [] });
  assert.equal(voice.store.get().selfId, "artem", "identity comes from the room");
});

test("people who join later get their saved volume; known ones are not resent", async () => {
  const { engine, volumes, voice } = setup();
  volumes.setVolume("zhenya", 40);
  volumes.setMuted("zhenya", true);
  await voice.join("lobby");
  engine.calls = [];
  const update = {
    selfId: "me",
    members: [
      { userId: "artem", name: "artem", micMuted: false },
      { userId: "zhenya", name: "Женя", micMuted: false },
    ],
  };
  engine.announce(update);
  engine.announce(update);
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(engine.calls, ["volume:zhenya:40", "localMute:zhenya:true"]);
  assert.deepEqual(voice.prefsOf("zhenya"), { volume: 40, muted: true });
});

test("membership updates outside a channel are ignored", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  engine.announce({ selfId: "me", members: [{ userId: "lena", name: "lena", micMuted: false }] });
  await voice.leave();
  engine.announce({ selfId: "me", members: [] });
  assert.deepEqual(voice.store.get().camp.channels[0]?.memberIds, ["lena"], "last known list kept");
});

test("watching a stream in your channel just opens it", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  engine.calls.length = 0;
  await voice.watchStream("lena", "lobby");
  assert.deepEqual(engine.calls, ["watch:lena"]);
});

test("watching a stream in another channel comes over first", async () => {
  const { engine, voice } = setup();
  await voice.join("afk");
  engine.calls.length = 0;
  await voice.watchStream("lena", "lobby");
  assert.equal(voice.store.get().channelId, "lobby");
  assert.equal(engine.calls.at(-1), "watch:lena");
  assert.ok(engine.calls.length > 1, "the room changed first");
});

test("your own stream opens where you are, and nothing moves you", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  engine.calls.length = 0;
  const selfId = voice.store.get().selfId;
  await voice.watchStream(selfId, "afk");
  assert.deepEqual(engine.calls, [`watch:${selfId}`]);
  assert.equal(voice.store.get().channelId, "lobby");
});

test("volume menu cannot be opened for yourself", () => {
  const { voice } = setup();
  voice.openVolumeMenu({ userId: "me", x: 0, y: 0 });
  assert.equal(voice.store.get().volumeMenu, null);
  voice.openVolumeMenu({ userId: "lena", x: 10, y: 20 });
  assert.equal(voice.store.get().volumeMenu?.userId, "lena");
  voice.closeVolumeMenu();
  assert.equal(voice.store.get().volumeMenu, null);
});

test("a server-side disconnect leaves the campfire and says why", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  engine.emit([{ userId: "lena", levelDb: -20, speaking: true }]);
  engine.disconnect("Вы зашли на этот сервер из другого окна");
  const s = voice.store.get();
  assert.equal(s.channelId, null);
  assert.deepEqual(s.speaking, {});
  assert.equal(s.error, "Вы зашли на этот сервер из другого окна");

  // A stale event after we already left changes nothing.
  voice.dismissError();
  engine.disconnect("late");
  assert.equal(voice.store.get().error, null);
});

test("the AFK campfire turns mic and sound off before connecting and restores them after", async () => {
  const { engine, voice } = setup();
  await voice.join("lobby");
  await voice.toggleMic(); // muted on purpose before going AFK
  engine.calls = [];

  await voice.join("afk");
  assert.deepEqual(
    engine.calls.slice(0, 3),
    ["deaf:true", "mic:true", "join:afk"],
    "silenced before the room connects",
  );
  assert.equal(voice.store.get().deafened, true);
  assert.equal(voice.store.get().micMuted, true);

  await voice.toggleDeafen(); // listening in AFK is allowed; the mic stays off
  assert.equal(voice.store.get().deafened, false);
  assert.equal(voice.store.get().micMuted, true);

  await voice.join("lobby");
  assert.equal(voice.store.get().deafened, false, "as before AFK");
  assert.equal(voice.store.get().micMuted, true, "it was muted before AFK, so it stays muted");
});

test("leaving AFK any way gives the sound back", async () => {
  const { voice } = setup();
  await voice.join("afk");
  assert.equal(voice.store.get().deafened, true);
  await voice.leave();
  assert.equal(voice.store.get().deafened, false);
  assert.equal(voice.store.get().micMuted, false);
});

test("the connection report shows while in a channel and goes with it", async () => {
  const { engine, voice } = setup();
  engine.report({ quality: "excellent", rttMs: 20, reconnecting: false });
  assert.equal(voice.store.get().link, null, "not in a channel: nothing to show");
  await voice.join("lobby");
  assert.equal(voice.store.get().link, null, "measuring");
  engine.report({ quality: "good", rttMs: 41, reconnecting: false });
  assert.deepEqual(voice.store.get().link, { quality: "good", rttMs: 41, reconnecting: false });
  await voice.join("afk");
  assert.equal(voice.store.get().link, null, "a new room is measured anew");
  engine.report({ quality: "excellent", rttMs: 18, reconnecting: false });
  await voice.leave();
  assert.equal(voice.store.get().link, null);
});

test("the stream button follows the engine, and a stream that ended by itself says why", () => {
  const { engine, voice } = setup();
  voice.start();
  assert.equal(voice.store.get().streaming, false);
  engine.reportStream({ live: true, note: null });
  assert.equal(voice.store.get().streaming, true);
  assert.equal(voice.store.get().error, null);
  engine.reportStream({ live: false, note: "Окно закрыто" });
  assert.equal(voice.store.get().streaming, false);
  assert.equal(voice.store.get().error, "Окно закрыто");
});

test("stopping the stream asks the engine and waits for its report", async () => {
  const { engine, voice } = setup();
  voice.start();
  engine.reportStream({ live: true, note: null });
  await voice.stopStream();
  assert.ok(engine.calls.includes("stopStream"));
  assert.equal(voice.store.get().streaming, true, "only the report turns the button back");
});

test("being forbidden to speak stops your stream; a snapshot without it does not", async () => {
  const { engine, voice } = setup();
  voice.start();
  engine.reportStream({ live: true, note: null });
  const state = (silenced: boolean) => ({
    name: "Лагерь",
    channels: [],
    presence: [],
    members: [{ userId: "me", name: "Я", role: "member" as const, silenced }],
  });
  voice.applyCampState(state(false));
  assert.ok(!engine.calls.includes("stopStream"));
  voice.applyCampState(state(true));
  await Promise.resolve();
  assert.ok(engine.calls.includes("stopStream"));
});

/** Pauses the test releases by hand: each `next()` ends the oldest one. */
function manualPauses() {
  const waiting: { ms: number; done: () => void }[] = [];
  const asked: number[] = [];
  return {
    asked,
    wait: (ms: number) =>
      new Promise<void>((done) => {
        asked.push(ms);
        waiting.push({ ms, done });
      }),
    /** Ends the oldest pause and lets the controller run until it waits again. */
    async next() {
      waiting.shift()?.done();
      for (let i = 0; i < 10; i++) await Promise.resolve();
    },
  };
}

function setupRejoin() {
  const engine = new FakeEngine();
  const pauses = manualPauses();
  const voice = new VoiceController(engine, new VolumeBook(new MemoryStorage()), camp, "me", pauses.wait);
  voice.start();
  return { engine, pauses, voice };
}

test("a lost connection keeps the channel and comes back after a pause (ADR-0087)", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.calls = [];

  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);
  let s = voice.store.get();
  assert.equal(s.channelId, "lobby", "still in the channel");
  assert.equal(s.error, null, "nothing to read yet: we are coming back");
  assert.equal(s.link?.reconnecting, true, "the panel says «Переподключение…»");
  assert.deepEqual(engine.calls, [], "not at once: the first pause comes first");

  await pauses.next();
  assert.deepEqual(engine.calls, ["join:lobby"]);
  s = voice.store.get();
  assert.equal(s.channelId, "lobby");
  assert.equal(s.link, null, "«Подключение…» until the new room measures itself");
  assert.deepEqual(pauses.asked, [1000]);
});

test("failed attempts wait longer each time, then give up and say why", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.calls = [];
  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);

  for (let i = 0; i < REJOIN_PAUSES_MS.length; i++) {
    engine.failNext = true;
    await pauses.next();
  }
  assert.deepEqual(pauses.asked, [...REJOIN_PAUSES_MS]);
  assert.equal(engine.calls.filter((c) => c === "join:lobby").length, REJOIN_PAUSES_MS.length);
  const s = voice.store.get();
  assert.equal(s.channelId, null);
  assert.equal(s.link, null);
  assert.equal(s.error, "Связь с каналом потеряна — зайдите в него снова");
});

test("being sent away is final: no coming back", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.calls = [];
  engine.disconnect("Вас убрали из канала", false);
  assert.equal(voice.store.get().channelId, null);
  assert.equal(voice.store.get().error, "Вас убрали из канала");
  assert.deepEqual(pauses.asked, [], "no pause, no attempt");
  assert.deepEqual(engine.calls, []);
});

test("leaving or going elsewhere while coming back stops the attempts", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);
  await voice.leave();
  engine.calls = [];
  await pauses.next();
  assert.deepEqual(engine.calls, [], "the user left: nobody joins behind their back");
  assert.equal(voice.store.get().channelId, null);

  await voice.join("lobby");
  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);
  await voice.join("afk"); // e.g. moved by a moderator meanwhile
  engine.calls = [];
  await pauses.next();
  assert.deepEqual(engine.calls, []);
  assert.equal(voice.store.get().channelId, "afk");
});

test("a click on the same channel while coming back tries at once", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);
  engine.calls = [];
  await voice.join("lobby");
  assert.deepEqual(engine.calls, ["join:lobby"]);
  await pauses.next();
  assert.deepEqual(engine.calls, ["join:lobby"], "the old loop stopped");
  assert.equal(voice.store.get().channelId, "lobby");
});

test("a channel the camp removed meanwhile is not come back to", async () => {
  const { engine, pauses, voice } = setupRejoin();
  await voice.join("lobby");
  engine.disconnect("Связь с каналом потеряна — зайдите в него снова", true);
  voice.applyCampState({
    name: camp.name,
    channels: [{ id: "afk", name: "AFK", kind: "voice", afk: true }],
    members: [{ userId: "me", name: "me", role: "member", silenced: false }],
    presence: [],
  });
  engine.calls = [];
  await pauses.next();
  assert.deepEqual(engine.calls, []);
  assert.equal(voice.store.get().channelId, null);
  assert.equal(voice.store.get().error, "Канал удалён");
});
