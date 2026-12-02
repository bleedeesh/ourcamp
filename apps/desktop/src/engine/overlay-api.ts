import { invoke } from "@tauri-apps/api/core";
import type { OverlayPrefs } from "../domain/overlay.ts";

/** The overlay's switch and corner (ADR-0101); Rust keeps them in `overlay.json`. */
export interface OverlayApi {
  prefs(): Promise<OverlayPrefs>;
  /** Keeps the choice and opens, moves or closes the overlay to match. */
  set(prefs: OverlayPrefs): Promise<OverlayPrefs>;
}

export class TauriOverlayApi implements OverlayApi {
  prefs(): Promise<OverlayPrefs> {
    return invoke("overlay_prefs");
  }

  set(prefs: OverlayPrefs): Promise<OverlayPrefs> {
    return invoke("overlay_set", { prefs });
  }
}

/** For the settings' layout in a browser: remembers the choice until the page closes. */
export class DemoOverlayApi implements OverlayApi {
  #prefs: OverlayPrefs = { enabled: true, corner: "topRight", hidePeople: false };

  prefs(): Promise<OverlayPrefs> {
    return Promise.resolve(this.#prefs);
  }

  set(prefs: OverlayPrefs): Promise<OverlayPrefs> {
    this.#prefs = prefs;
    return Promise.resolve(prefs);
  }
}
