import { useState, type MouseEvent, type PointerEvent } from "react";
import { canMove, editsChannels, mayEnter, selfRole } from "../domain/roster.ts";
import type { Channel, UserId } from "../domain/types.ts";
import { DEFAULT_VOLUME } from "../domain/volume.ts";
import { DROP_ATTRIBUTE, dropTarget } from "@ourcamp/ui/drag.ts";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";
import { DragGhost, useDragMove, type Drag, type Draggable } from "@ourcamp/ui/useDragMove.tsx";
import { Avatar } from "./Avatar.tsx";
import { ChannelMenu, NewChannel, type ChannelMenuAt } from "./ChannelEdit.tsx";
import { useCampsController } from "./camps-context.tsx";
import { useVoice, useVoiceController } from "./voice-context.tsx";

/** Dragging people between channels (ADR-0029). */
interface Dragging {
  readonly drag: Drag | null;
  readonly grab: (who: Draggable) => (e: PointerEvent<HTMLElement>) => void;
}

export function ChannelTree() {
  const channels = useVoice((s) => s.camp.channels);
  const camps = useCampsController();
  const { drag, grab } = useDragMove((userId, channelId) => void camps.moveMember(userId, channelId));
  // Moderators and admins change channels from here (ADR-0098).
  const mayEdit = useVoice((s) => editsChannels(selfRole(s.camp, s.selfId)));
  const [menu, setMenu] = useState<ChannelMenuAt | null>(null);
  return (
    <nav className="tree" aria-label={tr("Голосовые каналы", "Voice channels")}>
      {channels.map((channel) => (
        <ChannelNode key={channel.id} channel={channel} drag={drag} grab={grab} onMenu={mayEdit ? setMenu : undefined} />
      ))}
      {mayEdit && <NewChannel />}
      <DragGhost drag={drag} />
      {menu && <ChannelMenu key={menu.channelId} at={menu} close={() => setMenu(null)} />}
    </nav>
  );
}

function ChannelNode({
  channel,
  drag,
  grab,
  onMenu,
}: { channel: Channel; onMenu: ((at: ChannelMenuAt) => void) | undefined } & Dragging) {
  const camps = useCampsController();
  const current = useVoice((s) => s.channelId === channel.id);
  const enters = useVoice((s) => mayEnter(s.camp, s.selfId, channel));
  const selfId = useVoice((s) => s.selfId);
  const memberIds = current ? [...channel.memberIds, selfId] : channel.memberIds;
  const lit = memberIds.length > 0;

  return (
    <div
      className="channel"
      {...{ [DROP_ATTRIBUTE]: channel.id }}
      data-drop-target={(drag !== null && dropTarget(drag.from, drag.over) === channel.id) || undefined}
    >
      <button
        type="button"
        className="channel__row"
        aria-current={current ? "true" : undefined}
        aria-disabled={enters ? undefined : "true"}
        title={
          channel.afk
            ? tr("Отошёл: микрофон и звук выключаются, пока вы здесь", "AFK: your mic and sound are off while you’re here")
            : channel.closed
              ? tr(
                  "Закрытый канал: сами входят модераторы и админы, остальных переносят они",
                  "Locked channel: moderators and admins join on their own, they move everyone else in",
                )
              : undefined
        }
        onClick={() => void camps.enter(channel.id)}
        onContextMenu={(e) => {
          if (!onMenu) return;
          e.preventDefault();
          const rect = e.currentTarget.getBoundingClientRect();
          const fromPointer = e.clientX !== 0 || e.clientY !== 0;
          onMenu({ channelId: channel.id, x: fromPointer ? e.clientX : rect.left + 24, y: fromPointer ? e.clientY : rect.bottom });
        }}
        aria-haspopup={onMenu ? "dialog" : undefined}
      >
        {channel.afk ? (
          <Icon name="moon" size={20} className="channel__afk" />
        ) : (
          <Icon name="mic" size={20} className={lit ? "channel__voice channel__voice--lit" : "channel__voice"} />
        )}
        <span className="channel__name">{channel.name}</span>
        {channel.closed && <Icon name="lock" size={14} label={tr("Закрытый канал", "Locked channel")} className="channel__lock" />}
      </button>
      {lit && (
        <ul className="channel__members">
          {memberIds.map((id) => (
            <MemberRow key={id} userId={id} channelId={channel.id} drag={drag} grab={grab} />
          ))}
        </ul>
      )}
    </div>
  );
}

function MemberRow({ userId, channelId, drag, grab }: { userId: UserId; channelId: string } & Dragging) {
  const voice = useVoiceController();
  const member = useVoice((s) => s.camp.members[userId]);
  const isSelf = useVoice((s) => s.selfId === userId);
  const speaking = useVoice((s) => s.speaking[userId] === true);
  const selfMicMuted = useVoice((s) => s.micMuted);
  const selfDeafened = useVoice((s) => s.deafened);
  const prefs = useVoice((s) => s.prefs[userId]);
  // Yourself — to change channel; others — with a moderator's rights (ADR-0029).
  const movable = useVoice((s) => canMove(s.camp, s.selfId, userId));

  if (!member) return null;
  const micMuted = isSelf ? selfMicMuted : member.micMuted;
  const deafened = isSelf ? selfDeafened : member.deafened;
  const localMuted = prefs?.muted === true;
  const volume = prefs?.volume ?? DEFAULT_VOLUME;

  const openMenu = (e: MouseEvent<HTMLElement>) => {
    if (isSelf) return;
    e.preventDefault();
    const rect = e.currentTarget.getBoundingClientRect();
    // Keyboard activation has no pointer position; anchor under the row instead.
    const fromPointer = e.clientX !== 0 || e.clientY !== 0;
    voice.openVolumeMenu({
      userId,
      x: fromPointer ? e.clientX : rect.left + 24,
      y: fromPointer ? e.clientY : rect.bottom,
    });
  };

  return (
    <li>
      <button
        type="button"
        className="member"
        data-self={isSelf || undefined}
        data-draggable={movable || undefined}
        data-dragging={drag?.userId === userId || undefined}
        onPointerDown={movable ? grab({ userId, name: member.name, from: channelId }) : undefined}
        // The person's menu (volume, moderation) is a right click, as context menus are;
        // the left button is for dragging. Enter or Space on the row opens it too: a
        // keyboard click carries no mouse presses (`detail` 0).
        onClick={(e) => {
          if (e.detail === 0) openMenu(e);
        }}
        onContextMenu={openMenu}
        aria-haspopup={isSelf ? undefined : "dialog"}
        aria-label={
          isSelf
            ? `${member.name} (${tr("вы", "you")})`
            : `${member.name}, ${tr("громкость", "volume")} ${localMuted ? tr("заглушен", "muted") : `${volume}%`}`
        }
      >
        <Avatar member={member} size={24} speaking={speaking && !micMuted && !deafened && !member.silenced} />
        <span className="member__name" data-speaking={speaking || undefined}>
          {member.name}
        </span>
        {/* Your volume first: the role and LIVE are the person's, and stay at the edge. */}
        {!isSelf && (localMuted || volume !== DEFAULT_VOLUME) && (
          <span className="member__volume">{localMuted ? <Icon name="speakerOff" size={14} label={tr("Заглушен для вас", "Muted for you")} /> : `${volume}%`}</span>
        )}
        {member.role === "admin" && <Icon name="crown" size={14} label={tr("Админ сервера", "Server admin")} className="member__admin" />}
        {member.role === "moderator" && (
          <Icon name="shield" size={14} label={tr("Модератор сервера", "Server moderator")} className="member__moderator" />
        )}
        {member.streaming && (
          // Not a <button>: the row itself is one, and buttons do not nest. Your own opens too
          // (ADR-0112).
          <span
            className="live-badge live-badge--watch"
            role="button"
            tabIndex={0}
            aria-label={isSelf ? tr("Смотреть свой стрим", "Watch your stream") : `${tr("Смотреть стрим", "Watch the stream")}: ${member.name}`}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              void voice.watchStream(userId, channelId);
            }}
            onKeyDown={(e) => {
              if (e.key !== "Enter" && e.key !== " ") return;
              e.preventDefault();
              e.stopPropagation();
              void voice.watchStream(userId, channelId);
            }}
          >
            LIVE
          </span>
        )}
        {member.silenced ? (
          <Icon name="mic" off size={15} label={tr("Говорить запрещено", "Silenced")} className="member__state member__state--silenced" />
        ) : deafened ? (
          <Icon name="headphones" off size={15} label={tr("Звук выключен", "Deafened")} className="member__state" />
        ) : (
          micMuted && <Icon name="mic" off size={15} label={tr("Микрофон выключен", "Mic muted")} className="member__state" />
        )}
      </button>
    </li>
  );
}

/** A member's picture (ADR-0035), or their initial on their colour until it arrives. */
