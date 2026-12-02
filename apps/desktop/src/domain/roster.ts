import type { CampState, ChannelInfo } from "../engine/camp-api.ts";
import type { ParticipantsUpdate } from "../engine/engine.ts";
import type { Camp, Channel, Member, Role, UserId } from "./types.ts";

const RANK: Record<Role, number> = { member: 0, moderator: 1, admin: 2 };

/**
 * Whether `actor` may move someone of `target`'s role (ADR-0029), as `Role::moves` in
 * oc-proto: moderators and admins, over their own rank and below. The camp checks it too.
 */
export function moves(actor: Role, target: Role): boolean {
  return RANK[actor] >= RANK.moderator && RANK[target] <= RANK[actor];
}

/**
 * Whether `actor` may kick or silence someone of `target`'s role (ADR-0033), as
 * `Role::governs` in oc-proto: moderators and admins, over lower ranks only.
 */
export function governs(actor: Role, target: Role): boolean {
  return RANK[actor] >= RANK.moderator && RANK[target] < RANK[actor];
}

/** Whether `role` may add channels, rename them, close and open them (ADR-0098), as `Role::edits_channels`. */
export function editsChannels(role: Role): boolean {
  return RANK[role] >= RANK.moderator;
}

/** Whether `role` may remove channels (ADR-0098): admins only, as `Role::removes_channels`. */
export function removesChannels(role: Role): boolean {
  return role === "admin";
}

/** Your role in the open camp; `member` until the camp says otherwise. */
export function selfRole(camp: Camp, selfId: UserId): Role {
  return camp.members[selfId]?.role ?? "member";
}

/**
 * Whether you may come into `channel` by yourself (ADR-0098): any open one; a closed one
 * as a moderator or admin. Anyone else gets in when one of them moves them there.
 */
export function mayEnter(camp: Camp, selfId: UserId, channel: Channel): boolean {
  return !channel.closed || editsChannels(selfRole(camp, selfId));
}

/** Whether you can kick or silence `userId` (never yourself). */
export function canGovern(camp: Camp, selfId: UserId, userId: UserId): boolean {
  const self = camp.members[selfId];
  const target = camp.members[userId];
  return userId !== selfId && self !== undefined && target !== undefined && governs(self.role, target.role);
}

/** Whether you can drag `userId` to another channel: yourself always, others by rank. */
export function canMove(camp: Camp, selfId: UserId, userId: UserId): boolean {
  if (userId === selfId) return true;
  const self = camp.members[selfId];
  const target = camp.members[userId];
  return self !== undefined && target !== undefined && moves(self.role, target.role);
}

/** Two-letter badge: initials of the first two words, or the first two letters. */
export function campShort(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  const letters = words.length >= 2 ? (words[0]?.[0] ?? "") + (words[1]?.[0] ?? "") : (words[0] ?? "").slice(0, 2);
  return letters.toUpperCase() || "?";
}

/**
 * The campfires of a camp's channel list, in its order (chats are not in the tree,
 * ADR-0026). Who sits at a campfire carries over from `current` by id; a new campfire
 * starts empty, a removed one disappears.
 */
export function campfiresOf(channels: readonly ChannelInfo[], current: readonly Channel[]): Channel[] {
  const seated = new Map(current.map((c) => [c.id, c.memberIds]));
  return channels
    .filter((c) => c.kind === "voice")
    .map((c) => ({ id: c.id, name: c.name, afk: c.afk, closed: c.closed === true, memberIds: seated.get(c.id) ?? [] }));
}

/** Avatar backgrounds for people the camp has no profile for (until accounts, M4). */
const AVATAR_COLORS = ["#6C8CFF", "#F2A65A", "#C792EA", "#8FD694", "#7FD1C7", "#4FC3F7", "#F28FAD"];

/** Same colour for the same person every time (FNV-1a of the id). */
export function avatarColor(userId: UserId): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < userId.length; i++) {
    hash = Math.imul(hash ^ userId.charCodeAt(i), 0x01000193) >>> 0;
  }
  return AVATAR_COLORS[hash % AVATAR_COLORS.length] ?? "#888888";
}

function newcomer(id: UserId, name: string): Member {
  return {
    id,
    name: name.trim() === "" ? id : name,
    color: avatarColor(id),
    micMuted: false,
    deafened: false,
    silenced: false,
    role: "member",
    streaming: false,
  avatar: null,
  };
}

/**
 * Applies the voice room's view of `channelId` to the camp (ADR-0011): the channel
 * holds exactly the room's members, each person sits in one channel only, unknown
 * people get a profile from the room, and mic state follows the room.
 */
export function applyRoster(camp: Camp, channelId: string, update: ParticipantsUpdate): Camp {
  const members: Record<UserId, Member> = { ...camp.members };
  const self = members[update.selfId];
  if (!self) members[update.selfId] = newcomer(update.selfId, update.selfId);

  for (const p of update.members) {
    const known = members[p.userId];
    members[p.userId] = known ? { ...known, micMuted: p.micMuted } : { ...newcomer(p.userId, p.name), micMuted: p.micMuted };
  }

  const here = new Set<UserId>([update.selfId, ...update.members.map((m) => m.userId)]);
  const channels = camp.channels.map((c) =>
    c.id === channelId
      ? { ...c, memberIds: update.members.map((m) => m.userId) }
      : { ...c, memberIds: c.memberIds.filter((id) => !here.has(id)) },
  );
  return { ...camp, members, channels };
}

/**
 * Applies the camp server's snapshot (ADR-0021, 0026): the camp's name and campfires as
 * they are now (renames, new and removed campfires), profiles (names, roles) for
 * everyone, and who sits at every campfire — except the one you are in, whose room
 * reports it sooner and more precisely (`applyRoster`). You are never listed by
 * presence: the tree adds you to your own campfire itself. Who is on air comes only from
 * here, for every campfire and you as well: the room does not say it (ADR-0049).
 */
export function applyCampState(camp: Camp, state: CampState, currentChannelId: string | null, selfId: UserId): Camp {
  const members: Record<UserId, Member> = { ...camp.members };
  const onAir = new Set(state.presence.flatMap((c) => c.members.filter((p) => p.streaming === true).map((p) => p.userId)));
  for (const info of state.members) {
    const known = members[info.userId] ?? newcomer(info.userId, info.name);
    members[info.userId] = {
      ...known,
      name: info.name,
      role: info.role,
      silenced: info.silenced,
      avatar: info.avatar ?? null,
      streaming: onAir.has(info.userId),
    };
  }
  const presence = new Map(state.presence.map((p) => [p.channelId, p.members]));
  const roomMembers = new Set(camp.channels.find((c) => c.id === currentChannelId)?.memberIds ?? []);
  const channels = campfiresOf(state.channels, camp.channels).map((c) => {
    if (c.id === currentChannelId) return c;
    const here = (presence.get(c.id) ?? []).filter((p) => p.userId !== selfId && !roomMembers.has(p.userId));
    for (const p of here) {
      const m = members[p.userId] ?? newcomer(p.userId, p.userId);
      members[p.userId] = { ...m, micMuted: p.micMuted };
    }
    return { ...c, memberIds: here.map((p) => p.userId) };
  });
  return { ...camp, name: state.name, short: campShort(state.name), members, channels };
}
