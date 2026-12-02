import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type RefObject } from "react";
import { removesChannels, selfRole } from "../domain/roster.ts";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { useCampsController } from "./camps-context.tsx";
import { useVoice } from "./voice-context.tsx";

/** Longest channel name, as the camp allows (`MAX_CHANNEL_NAME`). */
const MAX_NAME = 32;
const MARGIN = 8;

/** Where a channel's menu was asked for. */
export interface ChannelMenuAt {
  readonly channelId: string;
  readonly x: number;
  readonly y: number;
}

/**
 * A channel's menu for moderators and admins (ADR-0098): rename, close or open, and for
 * admins remove. The AFK campfire is only renamed.
 */
export function ChannelMenu({ at, close }: { at: ChannelMenuAt; close: () => void }) {
  const camps = useCampsController();
  const channel = useVoice((s) => s.camp.channels.find((c) => c.id === at.channelId));
  const mayRemove = useVoice((s) => removesChannels(selfRole(s.camp, s.selfId)));
  const ref = useRef<HTMLDivElement>(null);
  const position = usePlacement(ref, at);
  const [step, setStep] = useState<"menu" | "rename" | "remove">("menu");
  const [name, setName] = useState(channel?.name ?? "");

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    const onPointer = (e: PointerEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) close();
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onPointer);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onPointer);
    };
  }, [close]);

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("input, button")?.focus();
  }, [step]);

  // Removed while the menu was open.
  if (!channel) return null;

  const rename = (e: FormEvent) => {
    e.preventDefault();
    const wanted = name.trim();
    if (wanted === "" || wanted === channel.name) return close();
    void camps.renameChannel(channel.id, wanted).then((done) => done && close());
  };

  return (
    <div
      ref={ref}
      className="volume-menu channel-menu"
      role="dialog"
      aria-label={`Канал «${channel.name}»`}
      style={position ?? { left: at.x, top: at.y, visibility: "hidden" }}
    >
      <div className="volume-menu__head">
        <Icon name={channel.afk ? "moon" : channel.closed ? "lock" : "mic"} size={18} className="channel-menu__icon" />
        <span className="volume-menu__name channel-menu__title">{channel.name}</span>
      </div>
      {step === "rename" ? (
        <form className="channel-form" onSubmit={rename}>
          <div className="field">
            <input
              className="field__input"
              aria-label="Новое имя канала"
              value={name}
              maxLength={MAX_NAME}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <div className="menu-confirm__actions">
            <button type="submit" className="menu-confirm__button menu-confirm__button--accent" disabled={name.trim() === ""}>
              Сохранить
            </button>
            <button type="button" className="menu-confirm__button" onClick={() => setStep("menu")}>
              Отмена
            </button>
          </div>
        </form>
      ) : step === "remove" ? (
        <div className="menu-confirm" role="alertdialog" aria-label={`Удалить «${channel.name}»`}>
          <span>Удалить канал «{channel.name}»? Кто сидит в нём, окажется вне канала.</span>
          <span className="menu-confirm__actions">
            <button
              type="button"
              className="menu-confirm__button menu-confirm__button--danger"
              onClick={() => void camps.deleteChannel(channel.id).then(close)}
            >
              Удалить
            </button>
            <button type="button" className="menu-confirm__button" onClick={() => setStep("menu")}>
              Отмена
            </button>
          </span>
        </div>
      ) : (
        <div className="volume-menu__actions">
          <button type="button" className="menu-button" onClick={() => setStep("rename")}>
            <Icon name="pencil" size={16} />
            Переименовать
          </button>
          {!channel.afk && (
            <button
              type="button"
              className="menu-button"
              aria-pressed={channel.closed}
              onClick={() => void camps.setChannelClosed(channel.id, !channel.closed).then(close)}
            >
              <Icon name="lock" size={16} />
              {channel.closed ? "Открыть канал" : "Закрыть канал"}
            </button>
          )}
          {mayRemove && !channel.afk && (
            <button type="button" className="menu-button" data-danger onClick={() => setStep("remove")}>
              <Icon name="trash" size={16} />
              Удалить канал
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** A new campfire or chat, from the bottom of the tree (ADR-0098). */
export function NewChannel() {
  const camps = useCampsController();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"voice" | "text">("voice");
  const [closed, setClosed] = useState(false);
  const [busy, setBusy] = useState(false);

  const reset = () => {
    setOpen(false);
    setName("");
    setKind("voice");
    setClosed(false);
  };

  const create = (e: FormEvent) => {
    e.preventDefault();
    if (name.trim() === "" || busy) return;
    setBusy(true);
    void camps.createChannel(name, kind, closed).then((done) => {
      setBusy(false);
      if (done) reset();
    });
  };

  if (!open) {
    return (
      <button type="button" className="channel__row channel-new" onClick={() => setOpen(true)}>
        <Icon name="plus" size={18} />
        <span className="channel__name">Новый канал</span>
      </button>
    );
  }

  return (
    <form
      className="channel-form channel-form--new"
      aria-label="Новый канал"
      onSubmit={create}
      onKeyDown={(e) => {
        if (e.key === "Escape") reset();
      }}
    >
      <div className="field">
        <input
          className="field__input"
          aria-label="Имя канала"
          placeholder={kind === "voice" ? "Например, Катка" : "Например, Флуд"}
          value={name}
          maxLength={MAX_NAME}
          autoFocus
          onChange={(e) => setName(e.target.value)}
        />
      </div>
      <div className="channel-form__kinds" role="radiogroup" aria-label="Какой канал">
        <button type="button" role="radio" aria-checked={kind === "voice"} className="channel-form__kind" onClick={() => setKind("voice")}>
          <Icon name="mic" size={16} />
          Голосовой
        </button>
        <button type="button" role="radio" aria-checked={kind === "text"} className="channel-form__kind" onClick={() => setKind("text")}>
          <Icon name="chat" size={16} />
          Чат
        </button>
      </div>
      {kind === "voice" && (
        <label className="channel-form__closed">
          <input type="checkbox" checked={closed} onChange={(e) => setClosed(e.target.checked)} />
          <span>
            Закрытый
            <small>Сами входят только модераторы и админы, остальных переносят они</small>
          </span>
        </label>
      )}
      <div className="menu-confirm__actions">
        <button type="submit" className="menu-confirm__button menu-confirm__button--accent" disabled={name.trim() === "" || busy}>
          Создать
        </button>
        <button type="button" className="menu-confirm__button" onClick={reset}>
          Отмена
        </button>
      </div>
    </form>
  );
}

/** Keeps a menu opened at `at` inside the (small) window, also as it grows. */
function usePlacement(ref: RefObject<HTMLDivElement | null>, at: ChannelMenuAt) {
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const place = () => {
      const { width, height } = el.getBoundingClientRect();
      setPosition({
        left: Math.max(MARGIN, Math.min(at.x, window.innerWidth - width - MARGIN)),
        top: Math.max(MARGIN, Math.min(at.y, window.innerHeight - height - MARGIN)),
      });
    };
    place();
    const resized = new ResizeObserver(place);
    resized.observe(el);
    return () => resized.disconnect();
  }, [ref, at]);
  return position;
}
