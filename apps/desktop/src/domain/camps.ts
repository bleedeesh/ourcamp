import type {
  CampApi,
  CampDirective,
  CampLive,
  CampPreview,
  CampSummary,
  ChannelInfo,
  ChatUpdate,
  OpenCamp,
} from "../engine/camp-api.ts";
import { plural, tr } from "@ourcamp/ui/i18n.ts";
import { advance, unreadCount, type SeqByChat } from "./chat.ts";
import { createStore, type Store } from "../lib/store.ts";
import { avatarColor, campShort, campfiresOf, mayEnter } from "./roster.ts";
import type { Camp } from "./types.ts";
import type { VoiceController } from "./voice.ts";

/** What the main window shows. */
export type CampsView = "loading" | "empty" | "join" | "camp";

/** State of the link typed into the join form. */
export type LinkCheck =
  | { readonly state: "idle" }
  | { readonly state: "checking" }
  | { readonly state: "ok"; readonly preview: CampPreview }
  | { readonly state: "error"; readonly message: string };

export interface CampsState {
  readonly view: CampsView;
  /** Name the user goes by in camps (until accounts, M4). */
  readonly displayName: string;
  readonly camps: readonly CampSummary[];
  readonly currentId: string | null;
  /** The open camp's server is unreachable; its channels are the last known ones. */
  readonly offline: boolean;
  readonly switcherOpen: boolean;
  /** The camp menu asks "leave this camp?" instead of listing camps. */
  readonly leaveAsk: boolean;
  // Join form
  readonly link: string;
  readonly name: string;
  readonly check: LinkCheck;
  readonly joining: boolean;
  readonly joinError: string | null;
  /** Short confirmation ("link copied"). */
  readonly notice: string | null;
  /** Your avatar as this device keeps it (ADR-0035): offered in the join form. */
  readonly avatar: Uint8Array | null;
  /** Unread messages in the open camp's chats (ADR-0044), for the "Чат" button. */
  readonly unread: number;
  readonly error: string | null;
}

/** Placeholder until a camp is open: the camp view is not rendered then. */
export const NO_CAMP: Camp = { id: "", name: "", short: "", color: "#444444", channels: [], members: {} };

/**
 * `ourcamp://host[:port]/join|claim/<token>?…fp=<43>`, or an open camp's
 * `ourcamp://host[:port][/]?…fp=<43>` (ADR-0040) — enough to ask the camp about it.
 */
const PINNED_SHAPE = /^ourcamp:\/\/[^/?\s]+(\/(join|claim)\/[0-9a-z]+)?\/?\?\S*fp=[A-Za-z0-9_-]{43}/i;

/**
 * A domain with a certificate from an authority needs no pin (ADR-0042):
 * `ourcamp://ourcamp.kz[:port]`, or with a whole `/join/<16>` token. The name must end in
 * a top-level domain of letters, so an IP address (which needs its pin) never fits.
 */
const DOMAIN_SHAPE =
  /^ourcamp:\/\/([a-z0-9-]+\.)+[a-z]{2,}(:\d{1,5})?(\/(join\/[0-9a-z]{16}|claim\/[0-9a-z]{26}))?\/?(\?\S*)?$/i;

const looksComplete = (link: string): boolean => PINNED_SHAPE.test(link) || DOMAIN_SHAPE.test(link);

// The badge is recomputed on live renames too (roster.ts), so it lives there.
export { campShort };

/** "Создать свой сервер": the site's page on hosting one — downloads and the first steps. */
export const SERVER_PAGE = "https://bleedeesh.github.io/ourcamp/ru/#server";

/** The camp as the channel tree needs it: campfires only — chats are not in the tree. */
export function campFromOpen(open: OpenCamp): Camp {
  return {
    id: open.id,
    name: open.name,
    short: campShort(open.name),
    color: avatarColor(open.id),
    channels: campfiresOf(open.channels, []),
    members: {
      [open.self.userId]: {
        id: open.self.userId,
        name: open.self.name,
        color: avatarColor(open.self.userId),
        micMuted: false,
        deafened: false,
        silenced: false,
        role: open.self.role,
        streaming: false,
  avatar: null,
      },
    },
  };
}

/** The open camp's chats: its channels, each chat's last message, what is read here. */
interface OpenChats {
  readonly channels: readonly ChannelInfo[];
  readonly latest: SeqByChat;
  readonly read: SeqByChat;
  /** Your own messages count as read. */
  readonly selfId: string;
}

export interface CampsOptions {
  /** Puts text on the clipboard (the webview's in the app, a fake in tests). */
  readonly copy: (text: string) => Promise<void>;
  /** Builds the tree's camp from an opened one (the browser demo substitutes its people). */
  readonly toCamp?: (open: OpenCamp) => Camp;
}

/**
 * Which camp is open and how you get into one: the first-run screen, the join form
 * (paste a link, see where it leads, choose a name), the switcher and "copy invite".
 * Voice inside the open camp stays with `VoiceController`.
 */
export class CampsController {
  readonly store: Store<CampsState>;
  readonly #api: CampApi;
  readonly #voice: VoiceController;
  readonly #copy: (text: string) => Promise<void>;
  readonly #toCamp: (open: OpenCamp) => Camp;
  /** Bumped per link check; answers to older checks are dropped. */
  #checkSeq = 0;
  #unsubscribeLive: (() => void) | null = null;
  #unsubscribeDirective: (() => void) | null = null;
  #unsubscribeChat: (() => void) | null = null;
  #unsubscribeProfile: (() => void) | null = null;
  #unsubscribeLink: (() => void) | null = null;
  #chats: OpenChats = {
    channels: [],
    latest: {},
    read: {},
    selfId: "",
  };

  constructor(api: CampApi, voice: VoiceController, options: CampsOptions) {
    this.#api = api;
    this.#voice = voice;
    this.#copy = options.copy;
    this.#toCamp = options.toCamp ?? campFromOpen;
    this.store = createStore<CampsState>({
      view: "loading",
      displayName: "",
      camps: [],
      currentId: null,
      offline: false,
      switcherOpen: false,
      leaveAsk: false,
      link: "",
      name: "",
      check: { state: "idle" },
      joining: false,
      joinError: null,
      notice: null,
      avatar: null,
      unread: 0,
      error: null,
    });
  }

  /** Loads the camp list and opens the last camp (or shows the first-run screen). */
  /** Avatars by hash: fetched once per run (the app keeps them on disk as well). */
  readonly #avatars = new Map<string, Promise<Uint8Array>>();

  /**
   * A member's avatar of the open camp by the hash its snapshot names. A failure is not
   * remembered: the next render asks again.
   */
  avatarOf(userId: string, hash: string): Promise<Uint8Array> {
    const { currentId } = this.store.get();
    if (currentId === null) return Promise.reject(new Error("no camp open"));
    let picture = this.#avatars.get(hash);
    if (!picture) {
      picture = this.#api.avatar(currentId, userId, hash);
      this.#avatars.set(hash, picture);
      picture.catch(() => this.#avatars.delete(hash));
    }
    return picture;
  }

  /** Sets your avatar (bytes from `makeAvatar`) or drops it (ADR-0035). */
  async setAvatar(picture: Uint8Array | null): Promise<void> {
    try {
      await this.#api.setProfileAvatar(picture);
      this.store.patch({ avatar: picture });
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  /**
   * The settings window changed your name or avatar (ADR-0057). The name in the join form
   * follows unless you have typed another there.
   */
  async #followProfile(): Promise<void> {
    try {
      const [list, avatar] = await Promise.all([this.#api.list(), this.#api.profileAvatar()]);
      const { displayName, name } = this.store.get();
      this.store.patch({
        displayName: list.displayName,
        name: name === displayName ? list.displayName : name,
        avatar,
      });
    } catch {
      // What the form shows is only an offer: the next start reads it again.
    }
  }

  async start(): Promise<void> {
    this.#unsubscribeLive ??= this.#api.onLive((live) => this.#onLive(live));
    this.#unsubscribeDirective ??= this.#api.onDirective((d) => void this.#onDirective(d));
    this.#unsubscribeChat ??= this.#api.onChat((u) => this.#onChat(u));
    this.#unsubscribeProfile ??= this.#api.onProfileChanged(() => void this.#followProfile());
    void this.#api.profileAvatar().then(
      (avatar) => this.store.patch({ avatar }),
      () => {},
    );
    try {
      const list = await this.#api.list();
      this.store.patch({ displayName: list.displayName, camps: list.camps, name: list.displayName });
      const id = list.current ?? list.camps[0]?.id ?? null;
      if (id === null) this.store.patch({ view: "empty" });
      else await this.#open(id);
    } catch (err) {
      this.store.patch({ view: "empty", error: message(err) });
    }
    // Only now: a form opened earlier would be replaced by the camp that was opening. A link
    // that arrives in the meantime waits in the engine.
    this.#unsubscribeLink ??= this.#api.onLink(() => void this.#takeLink());
    await this.#takeLink();
  }

  // ---- join form ----

  /** A link from outside the app fills in the form; joining still takes a press (ADR-0078). */
  async #takeLink(): Promise<void> {
    const link = await this.#api.takeLink().catch(() => null);
    if (link === null) return;
    this.openJoin();
    await this.setLink(link);
  }

  openJoin(): void {
    const { displayName } = this.store.get();
    this.store.patch({
      view: "join",
      switcherOpen: false,
      link: "",
      name: displayName,
      check: { state: "idle" },
      joinError: null,
    });
  }

  cancelJoin(): void {
    this.store.patch({ view: this.store.get().currentId === null ? "empty" : "camp" });
  }

  /** Updates the link and, once it looks like an invite, asks the camp about it. */
  async setLink(link: string): Promise<void> {
    const seq = ++this.#checkSeq;
    const trimmed = link.trim();
    this.store.patch({ link, joinError: null });
    if (trimmed === "") return this.store.patch({ check: { state: "idle" } });
    if (!trimmed.toLowerCase().startsWith("ourcamp://")) {
      const text = tr("Это не ссылка OurCamp — она начинается с ourcamp://", "This isn’t an OurCamp link — those start with ourcamp://");
      return this.store.patch({ check: { state: "error", message: text } });
    }
    if (!looksComplete(trimmed)) {
      // Still being typed or cut short; say nothing until it could be complete.
      return this.store.patch({ check: { state: "idle" } });
    }
    this.store.patch({ check: { state: "checking" } });
    try {
      const preview = await this.#api.preview(trimmed);
      if (seq === this.#checkSeq) this.store.patch({ check: { state: "ok", preview } });
    } catch (err) {
      if (seq === this.#checkSeq) this.store.patch({ check: { state: "error", message: message(err) } });
    }
  }

  setName(name: string): void {
    this.store.patch({ name, joinError: null });
  }

  /** Whether "Войти на сервер" can be pressed. */
  canJoin(): boolean {
    const { check, name, joining } = this.store.get();
    return !joining && check.state === "ok" && check.preview.usable && name.trim() !== "";
  }

  async join(): Promise<void> {
    if (!this.canJoin()) return;
    const { link, name } = this.store.get();
    this.store.patch({ joining: true, joinError: null });
    try {
      const opened = await this.#api.join(link.trim(), name.trim());
      const list = await this.#api.list();
      this.store.patch({ camps: list.camps, displayName: list.displayName, joining: false });
      await this.#show(opened);
    } catch (err) {
      this.store.patch({ joining: false, joinError: message(err) });
    }
  }

  // ---- switcher ----

  toggleSwitcher(): void {
    this.store.patch({ switcherOpen: !this.store.get().switcherOpen, leaveAsk: false });
  }

  closeSwitcher(): void {
    this.store.patch({ switcherOpen: false, leaveAsk: false });
  }

  /** "Покинуть сервер" in the menu: ask first — coming back takes a new invite. */
  askLeave(): void {
    this.store.patch({ leaveAsk: true });
  }

  cancelLeave(): void {
    this.store.patch({ leaveAsk: false });
  }

  /**
   * Leaves the open camp: its voice, then the camp itself; opens the next camp in the
   * list, or the first-run screen when none is left.
   *
   * The list does not wait for the camp's answer: a camp that is gone takes seconds to time
   * out. The notice comes when the answer does (ADR-0106).
   */
  async leave(): Promise<void> {
    const { currentId, camps } = this.store.get();
    this.store.patch({ switcherOpen: false, leaveAsk: false });
    if (currentId === null) return;
    const name = camps.find((c) => c.id === currentId)?.name ?? "";
    await this.#voice.leave();
    // The device forgets the camp before it tells it, so the next camp may open meanwhile.
    const telling = this.#api.leave(currentId);
    const rest = camps.filter((c) => c.id !== currentId);
    this.store.patch({ camps: rest, currentId: null, offline: false });
    const next = rest[0]?.id;
    if (next === undefined) this.store.patch({ view: "empty" });
    else await this.#open(next);
    try {
      const told = await telling;
      this.store.patch({
        notice: told
          ? tr(`Вы покинули сервер «${name}»`, `You left the server “${name}”`)
          : tr(
              `Сервер «${name}» убран из списка. Он сейчас недоступен, поэтому там вы пока числитесь участником`,
              `Server “${name}” was removed from the list. It’s unavailable right now, so you’re still listed as a member there`,
            ),
      });
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  async switchTo(id: string): Promise<void> {
    this.store.patch({ switcherOpen: false });
    if (id === this.store.get().currentId) return;
    await this.#open(id);
  }

  /** Opens the site's page on hosting a server in the browser. */
  async openServerPage(): Promise<void> {
    this.store.patch({ switcherOpen: false });
    try {
      await this.#api.openLink(SERVER_PAGE);
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  async copyInvite(): Promise<void> {
    const { currentId } = this.store.get();
    this.store.patch({ switcherOpen: false });
    if (currentId === null) return;
    try {
      await this.#copy(await this.#api.invite(currentId));
      this.store.patch({ notice: tr("Ссылка-приглашение скопирована — отправьте её друзьям", "Invite link copied — send it to your friends") });
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  /**
   * Someone dragged onto another campfire (ADR-0029): yourself — you join it; anyone
   * else — the camp tells their app to (rights are checked there too).
   */
  async moveMember(userId: string, channelId: string): Promise<void> {
    if (userId === this.#voice.store.get().selfId) return this.enter(channelId);
    const { currentId } = this.store.get();
    if (currentId === null) return;
    try {
      await this.#api.moveMember(currentId, userId, channelId);
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  /**
   * Joins a campfire by yourself. A closed one lets in only moderators and admins
   * (ADR-0098): anyone else is told so here instead of by a failed join.
   */
  async enter(channelId: string): Promise<void> {
    const { camp, selfId } = this.#voice.store.get();
    const channel = camp.channels.find((c) => c.id === channelId);
    if (channel !== undefined && !mayEnter(camp, selfId, channel)) {
      this.store.patch({
        notice: tr(
          "Канал закрыт: войти можно, только если перенесёт модератор или админ",
          "This channel is locked: only a moderator or an admin can move you in",
        ),
      });
      return;
    }
    return this.#voice.join(channelId);
  }

  /** Adds a campfire or a chat (ADR-0098); the camp's snapshot shows it. */
  async createChannel(name: string, kind: "voice" | "text", closed: boolean): Promise<boolean> {
    const done = await this.#onCamp((id) => this.#api.createChannel(id, name.trim(), kind, kind === "voice" && closed));
    // Chats are not in the tree: say where it went.
    if (done && kind === "text") {
      const chat = name.trim();
      this.store.patch({ notice: tr(`Чат «${chat}» создан — он в окне чата`, `Chat “${chat}” created — it’s in the chat window`) });
    }
    return done;
  }

  /** Renames a channel (ADR-0098). */
  async renameChannel(channelId: string, name: string): Promise<boolean> {
    return this.#onCamp((id) => this.#api.changeChannel(id, channelId, { name: name.trim() }));
  }

  /** Closes a campfire or opens it (ADR-0098); whoever sits there stays. */
  async setChannelClosed(channelId: string, closed: boolean): Promise<boolean> {
    return this.#onCamp((id) => this.#api.changeChannel(id, channelId, { closed }));
  }

  /** Removes a channel; admins only (ADR-0098). */
  async deleteChannel(channelId: string): Promise<boolean> {
    return this.#onCamp((id) => this.#api.deleteChannel(id, channelId));
  }

  /** Runs a change on the open camp; `false` and the error shown when it failed. */
  async #onCamp(change: (id: string) => Promise<void>): Promise<boolean> {
    const { currentId } = this.store.get();
    if (currentId === null) return false;
    try {
      await change(currentId);
      return true;
    } catch (err) {
      this.store.patch({ error: message(err) });
      return false;
    }
  }

  /**
   * Kicks someone of a lower rank (ADR-0033). The camp's snapshot then drops them from
   * the tree; here we only say it happened.
   */
  async kick(userId: string): Promise<void> {
    const { currentId } = this.store.get();
    if (currentId === null) return;
    const name = this.#voice.store.get().camp.members[userId]?.name ?? "";
    try {
      await this.#api.kick(currentId, userId);
      this.store.patch({
        notice: tr(
          `«${name}» выгнан с сервера. Вернуться можно по приглашению`,
          `“${name}” was kicked from the server. They can come back with an invite`,
        ),
      });
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  /** Forbids someone of a lower rank to speak, or lifts it (ADR-0033); the snapshot shows it. */
  async setSilenced(userId: string, silenced: boolean): Promise<void> {
    const { currentId } = this.store.get();
    if (currentId === null) return;
    try {
      await this.#api.setSilenced(currentId, userId, silenced);
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  /** Live state of the open camp (ADR-0021); updates for a camp we already left are dropped. */
  #onLive(live: CampLive): void {
    if (live.campId !== this.store.get().currentId) return;
    this.store.patch({ offline: !live.online });
    if (!live.state) return;
    this.#voice.applyCampState(live.state);
    // A message event may have come before the snapshot that counts it: never back.
    let latest = this.#chats.latest;
    for (const [chat, seq] of Object.entries(live.state.chats ?? {})) latest = advance(latest, chat, seq);
    this.#setChats({ ...this.#chats, channels: live.state.channels, latest });
    // A rename shows in the switcher too, not only in the header.
    const { name } = live.state;
    const camps = this.store.get().camps;
    if (camps.some((c) => c.id === live.campId && c.name !== name)) {
      this.store.patch({ camps: camps.map((c) => (c.id === live.campId ? { ...c, name } : c)) });
    }
  }

  /** A message or a read mark in the open camp's chats, from any window (ADR-0044). */
  #onChat(update: ChatUpdate): void {
    const { currentId } = this.store.get();
    if (update.campId !== currentId) return;
    // A removed message keeps its number: the counts stay as they are.
    if (update.type === "deleted") return;
    if (update.type === "read") {
      this.#setChats({ ...this.#chats, read: advance(this.#chats.read, update.channelId, update.seq) });
      return;
    }
    const { channelId, seq, authorId } = update.message;
    const own = authorId === this.#chats.selfId;
    // What you wrote yourself is read, on this device and in every window.
    if (own) void this.#api.markRead(currentId, channelId, seq).catch(() => {});
    this.#setChats({
      ...this.#chats,
      latest: advance(this.#chats.latest, channelId, seq),
      read: own ? advance(this.#chats.read, channelId, seq) : this.#chats.read,
    });
  }

  #setChats(chats: OpenChats): void {
    this.#chats = chats;
    const unread = unreadCount(chats.channels, chats.latest, chats.read);
    if (unread !== this.store.get().unread) this.store.patch({ unread });
  }

  /** A moderator moved or kicked us (ADR-0028). */
  async #onDirective(directive: CampDirective): Promise<void> {
    if (directive.type === "moved") {
      if (directive.campId !== this.store.get().currentId) return;
      // Only someone in voice is moved; if we left meanwhile, stay out.
      if (this.#voice.store.get().channelId === null) return;
      await this.#voice.join(directive.channelId).catch(() => {});
      const channel = this.#voice.store.get().camp.channels.find((c) => c.id === directive.channelId);
      if (channel) {
        this.store.patch({ notice: tr(`Вас перенесли в канал «${channel.name}»`, `You were moved to the channel “${channel.name}”`) });
      }
      return;
    }
    const wasOpen = directive.campId === this.store.get().currentId;
    if (wasOpen) {
      await this.#voice.leave();
      // LiveKit put us out of the room too; the kick notice says why, not "removed".
      this.#voice.dismissError();
    }
    try {
      const list = await this.#api.list();
      this.store.patch({ camps: list.camps, switcherOpen: false, leaveAsk: false });
      if (wasOpen) {
        this.store.patch({ currentId: null, offline: false });
        const next = list.camps[0]?.id;
        if (next === undefined) this.store.patch({ view: "empty" });
        else await this.#open(next);
      }
      this.store.patch({
        notice: tr(
          `Вас выгнали с сервера «${directive.campName}». Вернуться можно по приглашению`,
          `You were kicked from the server “${directive.campName}”. You can come back with an invite`,
        ),
      });
    } catch (err) {
      this.store.patch({ error: message(err) });
    }
  }

  dismissNotice(): void {
    this.store.patch({ notice: null });
  }

  dismissError(): void {
    this.store.patch({ error: null });
  }

  async #open(id: string): Promise<void> {
    try {
      await this.#show(await this.#api.open(id));
    } catch (err) {
      this.store.patch({ error: message(err), view: this.store.get().currentId === null ? "empty" : "camp" });
    }
  }

  async #show(opened: OpenCamp): Promise<void> {
    await this.#voice.openCamp(this.#toCamp(opened), opened.self.userId);
    // Each chat's last message comes with the first snapshot.
    this.#setChats({ channels: opened.channels, latest: {}, read: opened.read, selfId: opened.self.userId });
    // Shown as last seen at once; whether the camp answers comes live (ADR-0106).
    this.store.patch({ view: "camp", currentId: opened.id, offline: false, error: null });
  }
}

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** "3 канала", "5 каналов", "1 канал". */
export function campfires(n: number): string {
  return `${n} ${plural(n, ["канал", "канала", "каналов"], ["channel", "channels"])}`;
}
