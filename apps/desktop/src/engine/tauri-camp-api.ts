import { invoke } from "@tauri-apps/api/core";
import type {
  ChannelChange,
  CampApi,
  CampDirective,
  CampList,
  CampLive,
  CampPreview,
  ChatContext,
  ChatMessage,
  ChatUpdate,
  OpenCamp,
  LinkPreview,
  OutgoingLink,
  OutgoingPhoto,
} from "./camp-api.ts";
import { subscribe } from "@ourcamp/ui/tauri-events.ts";
import { decodeBase64Url, encodeBase64Url } from "../domain/avatar.ts";

/** Event emitted by `src-tauri/src/lib.rs` (`CAMP_STATE_EVENT`). */
const CAMP_STATE_EVENT = "camp://state";
/** Event emitted by `src-tauri/src/lib.rs` (`CAMP_DIRECTIVE_EVENT`). */
const CAMP_DIRECTIVE_EVENT = "camp://directive";
/** Event emitted by `src-tauri/src/lib.rs` (`CAMP_CHAT_EVENT`). */
const CAMP_CHAT_EVENT = "camp://chat";
/** A link from outside is waiting (ADR-0078). Must match `LINK_EVENT` in `src-tauri/src/deep_link.rs`. */
const LINK_EVENT = "link://open";

/** Event emitted by `src-tauri/src/commands.rs` (`PROFILE_CHANGED_EVENT`). */
const PROFILE_CHANGED_EVENT = "profile://changed";

/** Camp commands of `src-tauri/src/commands.rs`. */
export class TauriCampApi implements CampApi {
  list(): Promise<CampList> {
    return invoke("camp_list");
  }

  preview(link: string): Promise<CampPreview> {
    return invoke("camp_preview", { link });
  }

  join(link: string, name: string): Promise<OpenCamp> {
    return invoke("camp_join", { link, name });
  }

  open(id: string): Promise<OpenCamp> {
    return invoke("camp_open", { id });
  }

  leave(id: string): Promise<boolean> {
    return invoke<boolean>("camp_leave", { id });
  }

  invite(id: string): Promise<string> {
    return invoke("camp_invite", { id });
  }

  moveMember(id: string, userId: string, channelId: string): Promise<void> {
    return invoke("camp_move_member", { id, userId, channelId });
  }

  createChannel(id: string, name: string, kind: "voice" | "text", closed: boolean): Promise<void> {
    return invoke("camp_create_channel", { id, name, kind, closed });
  }

  changeChannel(id: string, channelId: string, change: ChannelChange): Promise<void> {
    return invoke("camp_change_channel", { id, channelId, name: change.name ?? null, closed: change.closed ?? null });
  }

  deleteChannel(id: string, channelId: string): Promise<void> {
    return invoke("camp_delete_channel", { id, channelId });
  }

  async profileAvatar(): Promise<Uint8Array | null> {
    const picture = await invoke<string | null>("profile_avatar");
    return picture === null ? null : decodeBase64Url(picture);
  }

  setProfileAvatar(picture: Uint8Array | null): Promise<void> {
    return invoke("profile_set_avatar", { picture: picture === null ? null : encodeBase64Url(picture) });
  }

  setProfileName(name: string): Promise<void> {
    return invoke("profile_set_name", { name });
  }

  takeLink(): Promise<string | null> {
    return invoke("take_link");
  }

  onLink(listener: () => void): () => void {
    return subscribe<null>(LINK_EVENT, () => listener());
  }

  onProfileChanged(listener: () => void): () => void {
    return subscribe<null>(PROFILE_CHANGED_EVENT, () => listener());
  }

  async avatar(id: string, userId: string, hash: string): Promise<Uint8Array> {
    return decodeBase64Url(await invoke<string>("camp_avatar", { id, userId, hash }));
  }

  kick(id: string, userId: string): Promise<void> {
    return invoke("camp_kick", { id, userId });
  }

  setSilenced(id: string, userId: string, silenced: boolean): Promise<void> {
    return invoke("camp_set_silenced", { id, userId, silenced });
  }

  onLive(listener: (live: CampLive) => void): () => void {
    return subscribe<CampLive>(CAMP_STATE_EVENT, listener);
  }

  onDirective(listener: (directive: CampDirective) => void): () => void {
    return subscribe<CampDirective>(CAMP_DIRECTIVE_EVENT, listener);
  }

  history(id: string, channelId: string, before: number | null, limit: number): Promise<ChatMessage[]> {
    return invoke("chat_history", { id, channelId, before, limit });
  }

  send(
    id: string,
    channelId: string,
    text: string,
    photo: OutgoingPhoto | null,
    link: OutgoingLink | null,
  ): Promise<ChatMessage> {
    const encode = (p: OutgoingPhoto | null) =>
      p === null ? null : { bytes: encodeBase64Url(p.bytes), width: p.width, height: p.height };
    return invoke("chat_send", {
      id,
      channelId,
      text,
      photo: encode(photo),
      link: link === null ? null : { ...link, photo: encode(link.photo) },
    });
  }

  async linkPreview(url: string): Promise<LinkPreview | null> {
    const found = await invoke<{ title: string; description: string; picture: string | null } | null>("link_preview", {
      url,
    });
    if (found === null) return null;
    return { ...found, picture: found.picture === null ? null : decodeBase64Url(found.picture) };
  }

  openLink(url: string): Promise<void> {
    return invoke("open_link", { url });
  }

  deleteMessage(id: string, channelId: string, seq: number): Promise<void> {
    return invoke("chat_delete", { id, channelId, seq });
  }

  async photo(id: string, hash: string): Promise<Uint8Array> {
    return decodeBase64Url(await invoke<string>("chat_photo", { id, hash }));
  }

  markRead(id: string, channelId: string, seq: number): Promise<void> {
    return invoke("chat_mark_read", { id, channelId, seq });
  }

  onChat(listener: (update: ChatUpdate) => void): () => void {
    return subscribe<ChatUpdate>(CAMP_CHAT_EVENT, listener);
  }

  chatContext(): Promise<ChatContext | null> {
    return invoke("chat_context");
  }
}
