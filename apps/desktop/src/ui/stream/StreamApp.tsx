import { useEffect, useRef, useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { subscribe } from "@ourcamp/ui/tauri-events.ts";
import {
  MAX_STREAM_VOLUME,
  physicalRect,
  qualityText,
  readStreamVolume,
  saveStreamVolume,
  streamerOf,
  viewersText,
  waitingText,
  watcherGroup,
  type StreamView,
  type ViewStatus,
} from "../../domain/stream-view.ts";
import { VOLUME_STEP } from "../../domain/volume.ts";
import type { CampApi } from "../../engine/camp-api.ts";
import { DemoCampApi } from "../../engine/demo-camp-api.ts";
import { TauriCampApi } from "../../engine/tauri-camp-api.ts";
import { isTauri } from "../../engine/tauri-engine.ts";
import { Avatar } from "../Avatar.tsx";
import { AvatarSourceContext } from "../avatar-url.ts";
import { useCampAvatars, useCampNow } from "../use-camp-now.ts";
import { tr } from "@ourcamp/ui/i18n.ts";

/** Must match `VIEW_EVENT` in `src-tauri/src/stream/view/mod.rs`. */
const STREAM_VIEW_EVENT = "stream://view";
/** Must match `INPUT_EVENT` there. */
const STREAM_INPUT_EVENT = "stream://input";
/** Must match `READY_EVENT` there. */
const STREAM_READY_EVENT = "stream://ready";

const NOTHING_YET: ViewStatus = { live: false, height: 0, fps: 0, watchers: [], sound: false, unreachable: false };
/** The demo in a browser has no stream: for the layout only. */
const DEMO_VIEW: StreamView = {
  userId: "lena",
  name: "Лена",
  status: { live: true, height: 1080, fps: 60, watchers: ["dima", "artem", "max", "olya", "kirill", "sveta", "gena"], sound: true, unreachable: false },
};

const api: CampApi = isTauri() ? new TauriCampApi() : new DemoCampApi();

/** The viewer's window (M6 step 3, ADR-0053): the mockup's screen 12. */
export function StreamApp() {
  const [view, setView] = useState<StreamView | null>(isTauri() ? null : DEMO_VIEW);
  const camp = useCampNow(api);
  const avatars = useCampAvatars(api, camp.id);
  const [seen, setSeen] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [volume, setVolume] = useState(() => readStreamVolume(window.localStorage));
  // For the listeners, set up once: they need the value of the moment.
  const fullscreenNow = useRef(false);
  const picture = useRef<HTMLDivElement>(null);

  const place = () => {
    const element = picture.current;
    if (!element || !isTauri()) return;
    const rect = physicalRect(element.getBoundingClientRect(), window.devicePixelRatio);
    void invoke("stream_place", rect);
  };

  // After the page has laid out what changed: the next frame but one.
  const placeSoon = () => requestAnimationFrame(() => requestAnimationFrame(place));

  // Keeps the window's state and the page's in step: Esc and a double click on the
  // picture come from Rust, the button from here.
  const setWindowFullscreen = (on: boolean) => {
    fullscreenNow.current = on;
    setFullscreen(on);
    // The page lays out again once the window has its new size; one more look after that.
    if (isTauri()) void getCurrentWindow().setFullscreen(on).then(placeSoon);
  };

  useEffect(() => {
    if (!isTauri()) return undefined;
    // On opening and on "ready": the page can load before the viewer is up, or after.
    const sync = () => {
      void invoke<StreamView | null>("stream_view").then((now) => {
        if (now) setView(now);
        place();
      });
    };
    const stopReady = subscribe<null>(STREAM_READY_EVENT, sync);
    const stopView = subscribe<ViewStatus>(STREAM_VIEW_EVENT, (status) => {
      setView((v) => (v ? { ...v, status } : v));
    });
    sync();
    return () => {
      stopReady();
      stopView();
    };
  }, []);

  // Rust plays the sound and holds its volume; this page remembers it between sessions.
  useEffect(() => {
    saveStreamVolume(window.localStorage, volume);
    if (isTauri()) void invoke("stream_volume", { percent: volume });
  }, [volume]);

  useEffect(() => {
    const onInput = (input: string) => {
      if (input === "doubleClick") setWindowFullscreen(!fullscreenNow.current);
      if (input === "escape" && fullscreenNow.current) setWindowFullscreen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onInput("escape");
    };
    window.addEventListener("keydown", onKey);
    const stopInput = isTauri() ? subscribe<string>(STREAM_INPUT_EVENT, onInput) : undefined;
    return () => {
      window.removeEventListener("keydown", onKey);
      stopInput?.();
    };
  }, []);

  useEffect(() => {
    const element = picture.current;
    if (!element) return undefined;
    // The picture's size in the page is not all: the window can be resized or go to a screen
    // of another scale while it keeps its size in CSS pixels, or move within the page.
    const observer = new ResizeObserver(place);
    observer.observe(element);
    window.addEventListener("resize", placeSoon);
    const stopScale = isTauri() ? getCurrentWindow().onScaleChanged(placeSoon) : undefined;
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", placeSoon);
      void stopScale?.then((stop) => stop());
    };
  }, []);

  const status = view?.status ?? NOTHING_YET;
  useEffect(() => {
    if (status.live) setSeen(true);
  }, [status.live]);

  const minimize = () => {
    if (isTauri()) void getCurrentWindow().minimize();
  };
  // Closes only the viewing: the voice stays (ADR-0049).
  const close = () => {
    if (isTauri()) void getCurrentWindow().close();
    else window.close();
  };
  const streamer = streamerOf(camp.state, view?.userId ?? "", view?.name ?? "?");
  const title = view ? `${tr("Стрим", "Stream")} · ${streamer.name}` : tr("Стрим", "Stream");
  const quality = qualityText(status);
  const group = watcherGroup(camp.state, status.watchers);
  const viewers = Math.max(status.watchers.length, 1);
  // A full screen window has nowhere to be dragged to.
  const drag = fullscreen ? {} : { "data-tauri-drag-region": true };

  return (
    <div className="stream-app" data-fullscreen={fullscreen || undefined}>
      <header className="titlebar" {...drag}>
        <span className="titlebar__brand titlebar__brand--chat" {...drag}>
          <Icon name="screen" size={14} />
          <span className="titlebar__title" {...drag}>
            {title}
          </span>
        </span>
        <button type="button" className="titlebar__button" aria-label={tr("Свернуть", "Minimize")} onClick={minimize}>
          <Icon name="minimize" size={14} />
        </button>
        <button type="button" className="titlebar__button titlebar__button--close" aria-label={tr("Закрыть окно", "Close window")} onClick={close}>
          <Icon name="close" size={14} />
        </button>
      </header>
      <div className="stream-app__picture" ref={picture} data-demo={!isTauri() || undefined}>
        {!status.live && <p className="stream-app__waiting">{waitingText(status, seen)}</p>}
      </div>
      <footer className="stream-panel">
        <AvatarSourceContext.Provider value={avatars}>
          <Avatar member={streamer} size={fullscreen ? 22 : 32} speaking={false} />
          <span className="stream-panel__who">
            <span className="stream-panel__name">{view ? streamer.name : ""}</span>
            <span className="stream-panel__quality">{quality}</span>
          </span>
          {status.live && <span className="live-badge">LIVE</span>}
          {/* Who is watching now (ADR-0100); the names come on hover. */}
          <span className="stream-panel__viewers" title={group.faces.map((f) => f.name).join(", ")}>
            {group.faces.length > 0 && (
              <span className="avatar-group" aria-hidden="true">
                {group.faces.map((face) => (
                  <Avatar key={face.id} member={face} size={fullscreen ? 18 : 22} speaking={false} />
                ))}
                {group.more > 0 && <span className="avatar-group__more">+{group.more}</span>}
              </span>
            )}
            {viewersText(viewers)}
          </span>
        </AvatarSourceContext.Provider>
        <span className="stream-panel__spacer" />
        <span className="stream-panel__volume" data-off={!status.sound || undefined} title={status.sound ? undefined : tr("Этот стрим идёт без звука", "This stream has no sound")}>
          <Icon name="speaker" size={16} />
          <input
            className="volume-slider"
            type="range"
            min="0"
            max={MAX_STREAM_VOLUME}
            step={VOLUME_STEP}
            value={volume}
            aria-label={tr("Громкость стрима", "Stream volume")}
            disabled={!status.sound}
            style={{ "--fill": `${(volume / MAX_STREAM_VOLUME) * 100}%` } as CSSProperties}
            onChange={(e) => setVolume(Number(e.target.value))}
          />
          <span className="stream-panel__percent">{volume} %</span>
        </span>
        <button
          type="button"
          className="stream-panel__button"
          aria-label={fullscreen ? tr("Выйти из полноэкранного режима", "Exit full screen") : tr("Во весь экран", "Full screen")}
          onClick={() => setWindowFullscreen(!fullscreen)}
        >
          <Icon name={fullscreen ? "fullscreenExit" : "fullscreen"} size={fullscreen ? 16 : 18} />
        </button>
      </footer>
    </div>
  );
}
