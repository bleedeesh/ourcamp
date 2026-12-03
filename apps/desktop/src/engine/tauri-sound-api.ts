import { invoke } from "@tauri-apps/api/core";
import { subscribe } from "@ourcamp/ui/tauri-events.ts";
import type { CueSettings, Hotkey, MicInput, MicMode, NoiseStrength, SoundApi, SoundSettings, TalkKey } from "./sound-api.ts";

/** Event emitted by `src-tauri/src/lib.rs` (`SOUND_EVENT`). */
const SOUND_EVENT = "sound://changed";

/** Sound commands of `src-tauri/src/commands.rs`. */
export class TauriSoundApi implements SoundApi {
  settings(): Promise<SoundSettings> {
    return invoke("sound_view");
  }

  setOutput(device: string | null): Promise<SoundSettings> {
    return invoke("sound_set_output", { device });
  }

  setMicrophone(device: string | null): Promise<SoundSettings> {
    return invoke("sound_set_microphone", { device });
  }

  setVolume(percent: number, save: boolean): Promise<void> {
    return invoke("sound_set_volume", { percent, save });
  }

  setMicMode(mode: MicMode): Promise<SoundSettings> {
    return invoke("sound_set_mic_mode", { mode });
  }

  setThreshold(db: number, save: boolean): Promise<void> {
    return invoke("sound_set_threshold", { db, save });
  }

  setTalkKey(key: TalkKey | null): Promise<SoundSettings> {
    return invoke("sound_set_talk_key", { key });
  }

  setMuteKey(key: Hotkey | null): Promise<SoundSettings> {
    return invoke("sound_set_mute_key", { key });
  }

  setProcessing(noiseSuppression: boolean, echoCancellation: boolean): Promise<SoundSettings> {
    return invoke("sound_set_processing", { noiseSuppression, echoCancellation });
  }

  setNoiseStrength(strength: NoiseStrength): Promise<SoundSettings> {
    return invoke("sound_set_noise_strength", { strength });
  }

  setCues(cues: CueSettings): Promise<SoundSettings> {
    return invoke("sound_set_cues", { cues });
  }

  micCheck(on: boolean): Promise<void> {
    return invoke("sound_mic_check", { on });
  }

  micInput(): Promise<MicInput> {
    return invoke("sound_mic_input");
  }

  onChanged(listener: (settings: SoundSettings) => void): () => void {
    return subscribe<SoundSettings>(SOUND_EVENT, listener);
  }
}
