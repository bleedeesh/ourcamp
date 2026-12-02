import { invoke } from "@tauri-apps/api/core";

/** The chat window's choice, as `ChatWindowPrefs` in Rust (ADR-0103). */
export interface ChatWindowPrefs {
  /** The chat stands against the main window, as tall as it, and the two move as one. */
  readonly attached: boolean;
}

/** The settings' "Чат"; Rust keeps it in `chat-window.json`. */
export interface ChatWindowApi {
  prefs(): Promise<ChatWindowPrefs>;
  /** Keeps the choice; an open chat window opens anew to match. */
  set(prefs: ChatWindowPrefs): Promise<ChatWindowPrefs>;
}

export class TauriChatWindowApi implements ChatWindowApi {
  prefs(): Promise<ChatWindowPrefs> {
    return invoke("chat_window_prefs");
  }

  set(prefs: ChatWindowPrefs): Promise<ChatWindowPrefs> {
    return invoke("chat_window_set", { prefs });
  }
}

/** For the settings' layout in a browser: remembers the choice until the page closes. */
export class DemoChatWindowApi implements ChatWindowApi {
  #prefs: ChatWindowPrefs = { attached: false };

  prefs(): Promise<ChatWindowPrefs> {
    return Promise.resolve(this.#prefs);
  }

  set(prefs: ChatWindowPrefs): Promise<ChatWindowPrefs> {
    this.#prefs = prefs;
    return Promise.resolve(prefs);
  }
}
