// The choices of a sound device and of how the microphone turns on, in the settings window
// (ADR-0066, ADR-0069, ADR-0105).

import { tr } from "@ourcamp/ui/i18n.ts";
import type { Hotkey, TalkKey } from "../engine/sound-api.ts";

/** The range of the threshold, dBFS; `MIN_THRESHOLD_DB` and `MAX_THRESHOLD_DB` in `oc-audio`. */
export const MIN_THRESHOLD_DB = -70;
export const MAX_THRESHOLD_DB = -10;

/** Where `db` falls on the bar and the slider above it, percent. */
export function meterPercent(db: number): number {
  const percent = ((db - MIN_THRESHOLD_DB) / (MAX_THRESHOLD_DB - MIN_THRESHOLD_DB)) * 100;
  return Math.min(100, Math.max(0, percent));
}

const KEY_NAMES: Readonly<Record<string, string>> = {
  Tab: "Tab",
  CapsLock: "Caps Lock",
  Enter: "Enter",
  Backspace: "Backspace",
  ShiftLeft: "Shift",
  ShiftRight: "Shift",
  ControlLeft: "Ctrl",
  ControlRight: "Ctrl",
  AltLeft: "Alt",
  AltRight: "Alt",
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
};

/**
 * The talk key for a key press, by the page's `code` (the key's place, so the label does not
 * change with the layout) and `keyCode` (on Windows, the virtual-key code the engine reads).
 * The Windows key opens the system's menu, so it does not qualify.
 */
export function talkKeyFromPress(code: string, keyCode: number): TalkKey | null {
  if (keyCode === 0 || code === "MetaLeft" || code === "MetaRight") return null;
  return { code: keyCode, label: keyName(code) };
}

function keyName(code: string): string {
  return (
    (code === "Space" ? tr("Пробел", "Space") : KEY_NAMES[code]) ??
    /^(?:Key|Digit)(.)$/.exec(code)?.[1] ??
    code.replace(/^Numpad/, "Num ").replace(/^Arrow/, tr("Стрелка ", "Arrow "))
  );
}

export interface Modifiers {
  readonly ctrl: boolean;
  readonly shift: boolean;
  readonly alt: boolean;
}

function hotkey(code: number, name: string, { ctrl, shift, alt }: Modifiers): Hotkey {
  const label = [ctrl && "Ctrl", shift && "Shift", alt && "Alt", name].filter(Boolean).join("+");
  return { code, ctrl, shift, alt, label };
}

/**
 * The mute key for a press, or `null` to go on waiting: a modifier alone is only the start of a
 * combination. A key that types needs a modifier: on its own it would turn the microphone off
 * in the middle of a word, since the key keeps working in other apps (ADR-0105).
 */
export function hotkeyFromPress(code: string, keyCode: number, modifiers: Modifiers): Hotkey | null {
  if (keyCode === 0 || /^(?:Shift|Control|Alt|Meta)(?:Left|Right)$/.test(code)) return null;
  const free = /^F\d+$/.test(code) || /^(?:Media|Audio)/.test(code) || code === "Pause" || code === "ScrollLock";
  if (!free && !modifiers.ctrl && !modifiers.alt && !modifiers.shift) return null;
  return hotkey(keyCode, keyName(code), modifiers);
}

/** The same for a mouse button: only the side ones, with or without modifiers. */
export function hotkeyFromMouse(button: number, modifiers: Modifiers): Hotkey | null {
  const side = talkKeyFromMouse(button);
  return side === null ? null : hotkey(side.code, side.label, modifiers);
}

/**
 * Whether the mute key and the talk key are one press: holding it to talk would also turn the
 * microphone off. The talk key is read without modifiers, so Ctrl+V still holds V.
 */
export function clashes(muteKey: Hotkey, talkKey: TalkKey | null): boolean {
  return talkKey !== null && muteKey.code === talkKey.code;
}

/** The talk key for a mouse button; of them, only the side ones are free for this. */
export function talkKeyFromMouse(button: number): TalkKey | null {
  // `button` counts from 0; these are the virtual-key codes VK_XBUTTON1 and VK_XBUTTON2.
  if (button === 3) return { code: 0x05, label: tr("Кнопка мыши 4", "Mouse button 4") };
  if (button === 4) return { code: 0x06, label: tr("Кнопка мыши 5", "Mouse button 5") };
  return null;
}

/** The threshold as the label says it. */
export function thresholdLabel(db: number): string {
  return `${String(Math.round(db)).replace("-", "−")} ${tr("дБ", "dB")}`;
}

/** A device choice as the list has it: the name, or this for "as in the system". */
export const AS_IN_SYSTEM = "";

export interface DeviceOption {
  readonly value: string;
  readonly label: string;
  readonly detail?: string;
}

/**
 * "As in the system" first, naming what that is now, then every device. A chosen device that
 * is not connected stays on the list: it is what the user wants back, and the app returns to
 * it when it is plugged in again.
 */
export function deviceOptions(
  devices: readonly string[],
  systemDevice: string | null,
  chosen: string | null,
): readonly DeviceOption[] {
  const options: DeviceOption[] = [
    systemDevice === null
      ? { value: AS_IN_SYSTEM, label: tr("Как в системе", "System default"), detail: tr("нет устройства", "no device") }
      : { value: AS_IN_SYSTEM, label: `${tr("Как в системе", "System default")}: ${systemDevice}` },
    ...devices.map((name) => ({ value: name, label: name })),
  ];
  if (chosen !== null && !devices.includes(chosen)) {
    options.push({ value: chosen, label: chosen, detail: tr("не подключено", "not connected") });
  }
  return options;
}

/** The list's value for a choice. */
export function deviceValue(chosen: string | null): string {
  return chosen ?? AS_IN_SYSTEM;
}

/** The choice for a list's value. */
export function deviceChoice(value: string): string | null {
  return value === AS_IN_SYSTEM ? null : value;
}
