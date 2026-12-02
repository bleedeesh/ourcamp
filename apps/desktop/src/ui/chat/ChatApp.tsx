import { useEffect, useRef, useState, type DragEvent, type RefObject } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { badgeText, unreadLabel } from "../../domain/chat.ts";
import { isTauri } from "../../engine/tauri-engine.ts";
import { Composer } from "./Composer.tsx";
import { Feed } from "./Feed.tsx";
import { useChat, useChatController } from "./chat-context.tsx";
import { makePhoto } from "./make-photo.ts";
import { tr } from "@ourcamp/ui/i18n.ts";

/** The chat window (M5 step 3, ADR-0046): the mockup's screen 9. */
export function ChatApp() {
  const chat = useChatController();
  const status = useChat((s) => s.status);
  const [viewing, setViewing] = useState<string | null>(null);

  // A photo dropped anywhere on the window goes into the composer.
  const drop = (e: DragEvent) => {
    const file = [...e.dataTransfer.files].find((f) => f.type.startsWith("image/"));
    if (!file) return;
    e.preventDefault();
    makePhoto(file).then(
      (photo) => chat.attach(photo),
      (err: unknown) => chat.fail(err instanceof Error ? err.message : String(err)),
    );
  };

  return (
    <div className="chat-app" onDragOver={(e) => e.preventDefault()} onDrop={drop}>
      <ChatTitleBar />
      {status === "none" ? (
        <p className="chat-empty">{tr("Откройте сервер в главном окне — здесь появятся его чаты", "Open a server in the main window — its chats will show up here")}</p>
      ) : status === "loading" ? (
        <div className="chat-app__body" aria-busy="true" />
      ) : (
        <ChatBody onView={setViewing} />
      )}
      {viewing !== null && <PhotoViewer url={viewing} onClose={() => setViewing(null)} />}
    </div>
  );
}

function ChatTitleBar() {
  const campName = useChat((s) => s.campName);
  const minimize = () => {
    if (isTauri()) void getCurrentWindow().minimize();
  };
  // The chat window closes for real; the main window keeps the camp (ADR-0046).
  const close = () => {
    if (isTauri()) void getCurrentWindow().close();
    else window.close();
  };
  return (
    <header className="titlebar" data-tauri-drag-region>
      <span className="titlebar__brand titlebar__brand--chat" data-tauri-drag-region>
        <Icon name="chat" size={14} />
        <span className="titlebar__title" data-tauri-drag-region>
          {campName ? `${tr("Чат", "Chat")} · ${campName}` : tr("Чат", "Chat")}
        </span>
      </span>
      <button type="button" className="titlebar__button" aria-label={tr("Свернуть", "Minimize")} onClick={minimize}>
        <Icon name="minimize" size={14} />
      </button>
      <button type="button" className="titlebar__button titlebar__button--close" aria-label={tr("Закрыть окно", "Close window")} onClick={close}>
        <Icon name="close" size={14} />
      </button>
    </header>
  );
}

function ChatBody({ onView }: { onView: (url: string) => void }) {
  const chats = useChat((s) => s.chats);
  return (
    <div className="chat-app__body">
      {chats.length === 0 ? (
        <p className="chat-empty">{tr("На этом сервере нет чатов — их добавляет владелец в окне сервера", "This server has no chats — the owner adds them in the server window")}</p>
      ) : (
        <>
          <ChatTabs />
          <Feed onView={onView} />
          <Composer />
        </>
      )}
    </div>
  );
}

function ChatTabs() {
  const chat = useChatController();
  const chats = useChat((s) => s.chats);
  const activeId = useChat((s) => s.activeId);
  const latest = useChat((s) => s.latest);
  const read = useChat((s) => s.read);
  const strip = useRef<HTMLDivElement>(null);
  const more = useOverflow(strip, chats.length);

  // The chosen chat is always in sight, however far along the row it is.
  useEffect(() => {
    strip.current
      ?.querySelector('[aria-selected="true"]')
      ?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "smooth" });
  }, [activeId, chats.length]);

  const page = (direction: 1 | -1) => {
    const el = strip.current;
    if (el) el.scrollBy({ left: direction * el.clientWidth * 0.7, behavior: "smooth" });
  };

  return (
    <div className="chat-tabs__wrap" data-more-left={more.left || undefined} data-more-right={more.right || undefined}>
      {more.left && (
        <button type="button" className="chat-tabs__more chat-tabs__more--left" aria-label={tr("Чаты левее", "Chats to the left")} tabIndex={-1} onClick={() => page(-1)}>
          <Icon name="back" size={16} />
        </button>
      )}
      <div ref={strip} className="chat-tabs" role="tablist" aria-label={tr("Чаты сервера", "Server chats")}>
        {chats.map((c) => {
          const unread = c.id === activeId ? 0 : Math.max(0, (latest[c.id] ?? 0) - (read[c.id] ?? 0));
          return (
            <button
              key={c.id}
              type="button"
              role="tab"
              className="chat-tabs__tab"
              aria-selected={c.id === activeId}
              aria-label={unread > 0 ? `${c.name}, ${unreadLabel(unread)}` : c.name}
              onClick={() => void chat.select(c.id)}
            >
              <span className="chat-tabs__name">{c.name}</span>
              {unread > 0 && (
                <span className="unread-badge" aria-hidden="true">
                  {badgeText(unread)}
                </span>
              )}
            </button>
          );
        })}
      </div>
      {more.right && (
        <button type="button" className="chat-tabs__more chat-tabs__more--right" aria-label={tr("Чаты правее", "Chats to the right")} tabIndex={-1} onClick={() => page(1)}>
          <Icon name="forward" size={16} />
        </button>
      )}
    </div>
  );
}

/**
 * Whether a row that scrolls sideways has more past its left and right edges, and a plain
 * mouse wheel that scrolls it: the webview turns the wheel sideways only with Shift held, and
 * the row has no scrollbar, so without this the chats past the edge could not be reached.
 */
function useOverflow(ref: RefObject<HTMLDivElement | null>, items: number) {
  const [more, setMore] = useState({ left: false, right: false });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const look = () => {
      const left = el.scrollLeft > 1;
      const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
      setMore((was) => (was.left === left && was.right === right ? was : { left, right }));
    };
    const wheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth) return;
      const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
      if (delta === 0) return;
      e.preventDefault();
      el.scrollLeft += delta;
    };
    look();
    const resized = new ResizeObserver(look);
    resized.observe(el);
    el.addEventListener("scroll", look, { passive: true });
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      resized.disconnect();
      el.removeEventListener("scroll", look);
      el.removeEventListener("wheel", wheel);
    };
  }, [ref, items]);
  return more;
}

/** A photo over the whole window; a click or Esc closes it. */
function PhotoViewer({ url, onClose }: { url: string; onClose: () => void }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  return (
    <div className="photo-viewer" role="dialog" aria-modal="true" aria-label={tr("Фото", "Photo")} onClick={onClose}>
      <img className="photo-viewer__image" src={url} alt="" />
      <button type="button" className="photo-viewer__close" aria-label={tr("Закрыть фото", "Close photo")} onClick={onClose}>
        <Icon name="close" size={18} />
      </button>
    </div>
  );
}
