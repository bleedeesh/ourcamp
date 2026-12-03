import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { Select } from "@ourcamp/ui/Select.tsx";
import {
  clashes,
  deviceChoice,
  deviceOptions,
  deviceValue,
  hotkeyFromMouse,
  hotkeyFromPress,
  MAX_THRESHOLD_DB,
  meterPercent,
  MIN_THRESHOLD_DB,
  talkKeyFromMouse,
  talkKeyFromPress,
  thresholdLabel,
} from "../../domain/sound.ts";
import type { Hotkey, MicMode, NoiseStrength, SoundApi, SoundSettings, TalkKey } from "../../engine/sound-api.ts";
import { tr } from "@ourcamp/ui/i18n.ts";

/** How often the bar asks for the level: the rate levels go by everywhere (~20 Hz). */
const METER_EVERY_MS = 50;

const voiceMode = (): { value: MicMode; label: string } => ({ value: "voice", label: tr("Голосом", "By voice") });
const keyMode = (): { value: MicMode; label: string } => ({ value: "key", label: tr("Пока зажата клавиша", "While a key is held") });
const strengths = (): { value: NoiseStrength; label: string }[] => [
  { value: "full", label: tr("Полное", "Full") },
  { value: "gentle", label: tr("Мягкое", "Gentle") },
];

const talkFromKey = (e: KeyboardEvent) => talkKeyFromPress(e.code, e.keyCode);
const talkFromMouse = (e: MouseEvent) => talkKeyFromMouse(e.button);
const muteFromKey = (e: KeyboardEvent) => hotkeyFromPress(e.code, e.keyCode, { ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey });
const muteFromMouse = (e: MouseEvent) => hotkeyFromMouse(e.button, { ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey });

/**
 * Takes the next key or side mouse button pressed as the choice; Esc changes nothing. Only
 * while waiting does it look at the keyboard (ADR-0069). A press that does not qualify, such
 * as Ctrl on its way to Ctrl+M, leaves it waiting.
 */
function KeyPicker<T extends { readonly label: string }>({
  value,
  fromKey,
  fromMouse,
  onPick,
}: {
  value: T | null;
  fromKey: (e: KeyboardEvent) => T | null;
  fromMouse: (e: MouseEvent) => T | null;
  onPick: (key: T) => void;
}) {
  const [waiting, setWaiting] = useState(false);

  useEffect(() => {
    if (!waiting) return undefined;
    const pick = (key: T | null) => {
      if (key === null) return;
      setWaiting(false);
      onPick(key);
    };
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.code === "Escape") setWaiting(false);
      else pick(fromKey(e));
    };
    const onMouse = (e: MouseEvent) => {
      const key = fromMouse(e);
      if (key !== null) e.preventDefault();
      pick(key);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onMouse, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onMouse, true);
    };
  }, [waiting, fromKey, fromMouse, onPick]);

  return (
    <button type="button" className="wide-button talk-key" data-waiting={waiting || undefined} onClick={() => setWaiting(!waiting)}>
      {waiting ? tr("Нажмите клавишу… (Esc — отмена)", "Press a key… (Esc to cancel)") : (value?.label ?? tr("Назначить клавишу", "Assign a key"))}
    </button>
  );
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/**
 * What the microphone hears against the threshold (ADR-0069). The bar is drawn past React:
 * twenty renders a second for one width would be waste. Outside a channel the microphone is
 * open for it only while it is on screen.
 */
function MicMeter({ api, threshold, onProblem }: { api: SoundApi; threshold: number | null; onProblem: (text: string) => void }) {
  const fill = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api.micCheck(true).catch((e: unknown) => onProblem(message(e)));
    const timer = setInterval(() => {
      void api.micInput().then(({ levelDb, open }) => {
        if (fill.current === null) return;
        fill.current.style.width = `${meterPercent(levelDb)}%`;
        fill.current.dataset["open"] = String(open);
      });
    }, METER_EVERY_MS);
    return () => {
      clearInterval(timer);
      void api.micCheck(false);
    };
  }, [api, onProblem]);

  return (
    <div className="mic-meter" aria-hidden="true">
      <div className="mic-meter__fill" ref={fill} />
      {threshold !== null && <div className="mic-meter__mark" style={{ left: `${meterPercent(threshold)}%` }} />}
    </div>
  );
}

export function Switch({ name, on, onChange }: { name: string; on: boolean; onChange: (on: boolean) => void }) {
  return (
    <div className="settings-switch">
      <span className="settings-switch__name">{name}</span>
      <button type="button" role="switch" className="settings-switch__track" aria-checked={on} aria-label={name} onClick={() => onChange(!on)}>
        <span className="settings-switch__thumb" />
      </button>
    </div>
  );
}

/** Devices and the overall volume (ADR-0066): they change at once, in a channel too. */
export function SoundTab({ api }: { api: SoundApi }) {
  const [sound, setSound] = useState<SoundSettings | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void api.settings().then(setSound, (e: unknown) => setProblem(message(e)));
    return api.onChanged(setSound);
  }, [api]);

  const choose = async (change: Promise<SoundSettings>) => {
    try {
      setProblem(null);
      setSound(await change);
    } catch (e) {
      setProblem(message(e));
    }
  };

  // Both keys are read on their own, so one press would do both jobs.
  const taken = (label: string) => setProblem(tr(`${label} уже занята`, `${label} is already taken`));

  const pickKey = useCallback(
    (key: TalkKey) => {
      if (sound?.muteKey != null && clashes(sound.muteKey, key)) return taken(key.label);
      setProblem(null);
      api.setTalkKey(key).then(setSound, (e: unknown) => setProblem(message(e)));
    },
    [api, sound],
  );

  const pickMuteKey = useCallback(
    (key: Hotkey | null) => {
      if (key !== null && clashes(key, sound?.talkKey ?? null)) return taken(key.label);
      setProblem(null);
      api.setMuteKey(key).then(setSound, (e: unknown) => setProblem(message(e)));
    },
    [api, sound],
  );

  const byKey = sound?.talkKeyWorks === true && sound.micMode === "key";

  const changeVolume = (volume: number, save: boolean) => {
    setSound((now) => (now === null ? now : { ...now, volume }));
    api.setVolume(volume, save).catch((e: unknown) => setProblem(message(e)));
  };

  const changeThreshold = (voiceThreshold: number, save: boolean) => {
    setSound((now) => (now === null ? now : { ...now, voiceThreshold }));
    api.setThreshold(voiceThreshold, save).catch((e: unknown) => setProblem(message(e)));
  };

  return (
    <div className="settings-section">
      <h2 className="settings-section__title">{tr("Звук", "Sound")}</h2>
      {sound !== null && (
        <>
          <span id="settings-mic" className="field__label">
            {tr("Микрофон", "Microphone")}
          </span>
          <Select
            labelledBy="settings-mic"
            value={deviceValue(sound.microphone)}
            options={deviceOptions(sound.microphones, sound.defaultMicrophone, sound.microphone)}
            onChange={(value) => void choose(api.setMicrophone(deviceChoice(value)))}
          />
          <span id="settings-output" className="field__label">
            {tr("Наушники или колонки", "Headphones or speakers")}
          </span>
          <Select
            labelledBy="settings-output"
            value={deviceValue(sound.output)}
            options={deviceOptions(sound.outputs, sound.defaultOutput, sound.output)}
            onChange={(value) => void choose(api.setOutput(deviceChoice(value)))}
          />
          <label className="volume-menu__label" htmlFor="settings-volume">
            {tr("Общая громкость", "Master volume")}
            <output htmlFor="settings-volume" className="volume-menu__value">
              {sound.volume}%
            </output>
          </label>
          <input
            id="settings-volume"
            className="volume-slider"
            type="range"
            min={0}
            max={100}
            value={sound.volume}
            style={{ "--fill": `${sound.volume}%` } as CSSProperties}
            onChange={(e) => changeVolume(Number(e.target.value), false)}
            onPointerUp={(e) => changeVolume(Number(e.currentTarget.value), true)}
            onKeyUp={(e) => changeVolume(Number(e.currentTarget.value), true)}
          />
          <span id="settings-mic-mode" className="field__label">
            {tr("Как включается микрофон", "How the mic turns on")}
          </span>
          <Select
            labelledBy="settings-mic-mode"
            value={sound.micMode}
            options={sound.talkKeyWorks ? [voiceMode(), keyMode()] : [voiceMode()]}
            onChange={(mode) => void choose(api.setMicMode(mode))}
          />
          <MicMeter api={api} threshold={byKey ? null : sound.voiceThreshold} onProblem={setProblem} />
          {!byKey ? (
            <>
              <label className="volume-menu__label" htmlFor="settings-threshold">
                {tr("Порог", "Threshold")}
                <output htmlFor="settings-threshold" className="volume-menu__value">
                  {thresholdLabel(sound.voiceThreshold)}
                </output>
              </label>
              <input
                id="settings-threshold"
                className="volume-slider"
                type="range"
                min={MIN_THRESHOLD_DB}
                max={MAX_THRESHOLD_DB}
                value={sound.voiceThreshold}
                style={{ "--fill": `${meterPercent(sound.voiceThreshold)}%` } as CSSProperties}
                onChange={(e) => changeThreshold(Number(e.target.value), false)}
                onPointerUp={(e) => changeThreshold(Number(e.currentTarget.value), true)}
                onKeyUp={(e) => changeThreshold(Number(e.currentTarget.value), true)}
              />
              <p className="settings-section__note">
                {tr("Голос идёт в канал, когда полоска заходит за отметку.", "Your voice goes to the channel when the bar passes the mark.")}
              </p>
            </>
          ) : (
            <>
              <span className="field__label">{tr("Клавиша", "Key")}</span>
              <KeyPicker value={sound.talkKey} fromKey={talkFromKey} fromMouse={talkFromMouse} onPick={pickKey} />
              <p className="settings-section__note">
                {sound.talkKey === null
                  ? tr("Пока клавиша не назначена, микрофон не включится.", "Until a key is assigned, the mic won’t turn on.")
                  : tr(
                      "Голос идёт в канал, пока клавиша зажата, даже если окно свёрнуто. В других программах она работает как обычно.",
                      "Your voice goes to the channel while the key is held, even with the window minimized. In other programs it works as usual.",
                    )}
              </p>
            </>
          )}
          {sound.talkKeyWorks && (
            <>
              <span className="field__label">{tr("Выключить и включить микрофон", "Mute and unmute the mic")}</span>
              <div className="settings-key">
                <KeyPicker value={sound.muteKey} fromKey={muteFromKey} fromMouse={muteFromMouse} onPick={pickMuteKey} />
                {sound.muteKey !== null && (
                  <button type="button" className="wide-button talk-key settings-key__clear" onClick={() => pickMuteKey(null)}>
                    {tr("Убрать", "Clear")}
                  </button>
                )}
              </div>
              <p className="settings-section__note">
                {tr(
                  "Необязательно. Работает, даже если окно свёрнуто. Подойдут F-клавиши, боковые кнопки мыши и сочетания с Ctrl, Shift или Alt: одна буква мешала бы печатать.",
                  "Optional. Works even with the window minimized. F-keys, side mouse buttons and combinations with Ctrl, Shift or Alt will do: a single letter would get in the way of typing.",
                )}
              </p>
            </>
          )}
          <Switch
            name={tr("Шумоподавление", "Noise suppression")}
            on={sound.noiseSuppression}
            onChange={(on) => void choose(api.setProcessing(on, sound.echoCancellation))}
          />
          {sound.noiseSuppression && (
            <>
              <span id="settings-noise-strength" className="field__label">
                {tr("Сила шумоподавления", "Noise suppression strength")}
              </span>
              <Select
                labelledBy="settings-noise-strength"
                value={sound.noiseStrength}
                options={strengths()}
                onChange={(strength) => void choose(api.setNoiseStrength(strength))}
              />
              <p className="settings-section__note">
                {sound.noiseStrength === "gentle"
                  ? tr(
                      "Фон приглушается, но слышен еле-еле, а голос звучит естественнее.",
                      "Background is turned down but still faintly there, and the voice sounds more natural.",
                    )
                  : tr("Убирает фон целиком: клавиатуру, вентилятор, хлопки.", "Removes background entirely: keyboard, fan, claps.")}
              </p>
            </>
          )}
          <Switch
            name={tr("Эхоподавление", "Echo cancellation")}
            on={sound.echoCancellation}
            onChange={(on) => void choose(api.setProcessing(sound.noiseSuppression, on))}
          />
        </>
      )}
      {problem !== null && (
        <p className="settings-section__error" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}
