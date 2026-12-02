import { badgeText, unreadLabel } from "../domain/chat.ts";
import { linkView, type LinkView } from "../domain/link.ts";
import { openChatWindow, openStreamStartWindow, openSettingsWindow } from "../engine/windows.ts";
import { Avatar } from "./Avatar.tsx";
import { useCamps } from "./camps-context.tsx";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";
import { useVoice, useVoiceController } from "./voice-context.tsx";

/** Signal bars and the ping (ADR-0030); quality and channel are in the tooltip. */
function Connection({ view, channel }: { view: LinkView; channel: string }) {
  return (
    <span
      className="link-status"
      data-tone={view.tone}
      role="status"
      title={tr(`${view.quality} · канал «${channel}»`, `${view.quality} · channel “${channel}”`)}
      aria-label={`${view.quality}, ${view.text}`}
    >
      <svg className="link-status__bars" width="16" height="14" viewBox="0 0 16 14" aria-hidden="true">
        {[0, 1, 2].map((i) => (
          <rect key={i} x={i * 6} y={9 - i * 4.5} width="4" height={5 + i * 4.5} rx="1.2" data-on={i < view.bars || undefined} />
        ))}
      </svg>
      <span className="link-status__ping">{view.text}</span>
    </span>
  );
}

export function BottomPanel() {
  const voice = useVoiceController();
  const channelName = useVoice((s) => s.camp.channels.find((c) => c.id === s.channelId)?.name ?? null);
  const self = useVoice((s) => s.camp.members[s.selfId]);
  const speaking = useVoice((s) => s.speaking[s.selfId] === true);
  const micMuted = useVoice((s) => s.micMuted);
  const deafened = useVoice((s) => s.deafened);
  const link = useVoice((s) => s.link);
  const streaming = useVoice((s) => s.streaming);
  const campOffline = useCamps((s) => s.offline);
  const unread = useCamps((s) => s.unread);
  // A moderator forbade speaking (ADR-0028): the button is locked until lifted.
  const silenced = self?.silenced === true;
  const micOff = micMuted || silenced;
  // Why a stream cannot start now; a stream going can always stop.
  const noStream = silenced
    ? tr("Модератор запретил вам говорить", "A moderator silenced you")
    : channelName === null
      ? tr("Сначала зайдите в канал", "Join a channel first")
      : null;

  return (
    <section className="panel" aria-label={tr("Голос и управление", "Voice and controls")}>
      {channelName !== null ? (
        <div className="panel__connection">
          <Connection view={linkView(link, !campOffline)} channel={channelName} />
          <button type="button" className="square-button square-button--danger" aria-label={tr("Выйти из голосового канала", "Leave the voice channel")} onClick={() => void voice.leave()}>
            <Icon name="leave" size={16} />
          </button>
        </div>
      ) : (
        <p className="panel__hint">{tr("Не в канале — выберите канал выше", "Not in a channel — pick one above")}</p>
      )}

      <div className="panel__self">
        {self && <Avatar member={self} size={32} speaking={speaking && !micOff} />}
        <span className="panel__who">
          <span className="panel__name">{self?.name}</span>
          <span className="panel__status" data-warning={silenced || undefined}>
            {silenced ? tr("Говорить запрещено", "Silenced") : channelName !== null ? tr("В канале", "In a channel") : tr("В сети", "Online")}
          </span>
        </span>
        <button
          type="button"
          className="square-button"
          data-off={micOff || undefined}
          aria-pressed={micOff}
          aria-disabled={silenced || undefined}
          aria-label={
            silenced
              ? tr("Микрофон: модератор запретил вам говорить", "Microphone: a moderator silenced you")
              : micMuted
                ? tr("Включить микрофон", "Turn on the microphone")
                : tr("Выключить микрофон", "Mute the microphone")
          }
          title={silenced ? tr("Модератор запретил вам говорить", "A moderator silenced you") : undefined}
          onClick={() => void voice.toggleMic()}
        >
          <Icon name="mic" off={micOff} />
        </button>
        <button
          type="button"
          className="square-button"
          data-off={deafened || undefined}
          aria-pressed={deafened}
          aria-label={deafened ? tr("Включить звук", "Undeafen") : tr("Выключить звук", "Deafen")}
          onClick={() => void voice.toggleDeafen()}
        >
          <Icon name="headphones" off={deafened} />
        </button>
        <button type="button" className="square-button" aria-label={tr("Настройки", "Settings")} onClick={() => void openSettingsWindow()}>
          <Icon name="gear" />
        </button>
      </div>

      {/* Chat and streams open their own windows (roadmap M5/M6). */}
      <div className="panel__windows">
        <button
          type="button"
          className="wide-button"
          aria-label={unread > 0 ? `${tr("Чат", "Chat")}, ${unreadLabel(unread)}` : tr("Чат", "Chat")}
          onClick={() => void openChatWindow()}
        >
          <Icon name="chat" size={18} />
          {tr("Чат", "Chat")}
          {unread > 0 && (
            <span className="unread-badge" aria-hidden="true">
              {badgeText(unread)}
            </span>
          )}
        </button>
        {streaming ? (
          <button type="button" className="wide-button wide-button--danger" onClick={() => void voice.stopStream()}>
            <Icon name="screen" size={18} />
            {tr("Остановить", "Stop")}
          </button>
        ) : (
          <button
            type="button"
            className="wide-button"
            aria-disabled={noStream !== null || undefined}
            title={noStream ?? undefined}
            onClick={() => {
              if (noStream === null) void openStreamStartWindow();
            }}
          >
            <Icon name="screen" size={18} />
            {tr("Стрим", "Stream")}
          </button>
        )}
      </div>
    </section>
  );
}
