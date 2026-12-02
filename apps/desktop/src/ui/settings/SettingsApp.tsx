import { useEffect, useMemo, useState, type FormEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import type { IconName } from "@ourcamp/ui/Icon.tsx";
import { APP_VERSION } from "@ourcamp/ui/version.ts";
import { canSaveName, MAX_NAME_CHARS, nameProblem } from "../../domain/settings.ts";
import type { CampApi } from "../../engine/camp-api.ts";
import { DemoCampApi } from "../../engine/demo-camp-api.ts";
import { DemoSoundApi } from "../../engine/demo-sound-api.ts";
import type { SoundApi } from "../../engine/sound-api.ts";
import { TauriCampApi } from "../../engine/tauri-camp-api.ts";
import { isTauri } from "../../engine/tauri-engine.ts";
import { TauriSoundApi } from "../../engine/tauri-sound-api.ts";
import { AvatarPicker } from "../AvatarPicker.tsx";
import { DemoChatWindowApi, TauriChatWindowApi, type ChatWindowApi } from "../../engine/chat-window-api.ts";
import { ChatTab } from "./ChatTab.tsx";
import { LanguageTab } from "./LanguageTab.tsx";
import { NotificationsTab } from "./NotificationsTab.tsx";
import { OverlayTab } from "./OverlayTab.tsx";
import { DemoOverlayApi, TauriOverlayApi, type OverlayApi } from "../../engine/overlay-api.ts";
import { SoundTab } from "./SoundTab.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

type Tab = "sound" | "notifications" | "overlay" | "chat" | "language" | "profile";

/** Outside React: a language switch remounts the window (`LangRoot`), and the tab stays. */
let openTab: Tab = "sound";

const tabs = (): readonly { readonly id: Tab; readonly title: string; readonly icon: IconName }[] => [
  { id: "sound", title: tr("Звук", "Sound"), icon: "headphones" },
  { id: "notifications", title: tr("Уведомления", "Notifications"), icon: "bell" },
  { id: "overlay", title: tr("Оверлей", "Overlay"), icon: "screen" },
  { id: "chat", title: tr("Чат", "Chat"), icon: "chat" },
  { id: "language", title: "Язык · Language", icon: "globe" },
  { id: "profile", title: tr("Профиль", "Profile"), icon: "user" },
];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Your name and avatar (ADR-0057): kept on this device, sent to the servers. */
function ProfileTab({ api }: { api: CampApi }) {
  const [saved, setSaved] = useState("");
  const [name, setName] = useState("");
  const [avatar, setAvatar] = useState<Uint8Array | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void api.list().then((list) => {
      setSaved(list.displayName);
      setName(list.displayName);
    });
    void api.profileAvatar().then(setAvatar);
  }, [api]);

  const changeAvatar = async (picture: Uint8Array | null) => {
    try {
      setProblem(null);
      await api.setProfileAvatar(picture);
      setAvatar(picture);
    } catch (e) {
      setProblem(message(e));
    }
  };

  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!canSaveName(name, saved)) return;
    try {
      setProblem(null);
      await api.setProfileName(name);
      const trimmed = name.trim();
      setSaved(trimmed);
      setName(trimmed);
    } catch (err) {
      setProblem(message(err));
    }
  };

  const wrong = name === "" && saved === "" ? null : nameProblem(name);
  const shown = wrong ?? problem;

  return (
    <form className="settings-section" onSubmit={(e) => void save(e)}>
      <h2 className="settings-section__title">{tr("Профиль", "Profile")}</h2>
      <AvatarPicker name={name} avatar={avatar} onChange={changeAvatar} />
      <label className="field__label" htmlFor="settings-name">
        {tr("Как вас называть", "Your name")}
      </label>
      <div className="settings-name">
        <div className="field settings-name__field">
          <input
            id="settings-name"
            className="field__input"
            value={name}
            maxLength={MAX_NAME_CHARS * 2}
            autoComplete="off"
            onChange={(e) => setName(e.target.value)}
          />
        </div>
        <button type="submit" className="primary-button settings-name__save" disabled={!canSaveName(name, saved)}>
          {tr("Сохранить", "Save")}
        </button>
      </div>
      {shown !== null && (
        <p className="settings-section__error" role="alert">
          {shown}
        </p>
      )}
      <p className="settings-section__note">
        {tr(
          "Открытый сервер увидит новое имя и аватарку сразу, остальные — когда вы их откроете.",
          "The open server sees the new name and avatar right away, the others — when you open them.",
        )}
      </p>
    </form>
  );
}

/** Arrives with a later step of M7 (ADR-0057). */
/** The settings window (M7, ADR-0057): the mockup's screen 13. */
export function SettingsApp() {
  const api = useMemo<CampApi>(() => (isTauri() ? new TauriCampApi() : new DemoCampApi()), []);
  const sound = useMemo<SoundApi>(() => (isTauri() ? new TauriSoundApi() : new DemoSoundApi()), []);
  const overlay = useMemo<OverlayApi>(() => (isTauri() ? new TauriOverlayApi() : new DemoOverlayApi()), []);
  const chatWindow = useMemo<ChatWindowApi>(() => (isTauri() ? new TauriChatWindowApi() : new DemoChatWindowApi()), []);
  const [tab, setTabState] = useState<Tab>(openTab);
  const setTab = (next: Tab) => {
    openTab = next;
    setTabState(next);
  };

  const minimize = () => {
    if (isTauri()) void getCurrentWindow().minimize();
  };
  const close = () => {
    if (isTauri()) void getCurrentWindow().close();
    else window.close();
  };

  return (
    <div className="settings-app">
      <header className="titlebar" data-tauri-drag-region>
        <span className="titlebar__brand titlebar__brand--chat" data-tauri-drag-region>
          <Icon name="gear" size={14} />
          <span className="titlebar__title" data-tauri-drag-region>
            {tr("Настройки", "Settings")}
          </span>
        </span>
        <button type="button" className="titlebar__button" aria-label={tr("Свернуть", "Minimize")} onClick={minimize}>
          <Icon name="minimize" size={14} />
        </button>
        <button type="button" className="titlebar__button titlebar__button--close" aria-label={tr("Закрыть окно", "Close window")} onClick={close}>
          <Icon name="close" size={14} />
        </button>
      </header>
      <div className="settings-app__main">
        <nav className="settings-nav" aria-label={tr("Разделы настроек", "Settings sections")}>
          {tabs().map((t) => (
            <button
              key={t.id}
              type="button"
              className="settings-nav__tab"
              aria-current={t.id === tab ? "page" : undefined}
              onClick={() => setTab(t.id)}
            >
              <Icon name={t.icon} size={16} />
              {t.title}
            </button>
          ))}
          <p className="settings-nav__version">OurCamp {APP_VERSION}</p>
        </nav>
        <main className="settings-app__body">
          {tab === "profile" && <ProfileTab api={api} />}
          {tab === "sound" && <SoundTab api={sound} />}
          {tab === "notifications" && <NotificationsTab api={sound} />}
          {tab === "overlay" && <OverlayTab api={overlay} />}
          {tab === "chat" && <ChatTab api={chatWindow} />}
          {tab === "language" && <LanguageTab />}
        </main>
      </div>
    </div>
  );
}
