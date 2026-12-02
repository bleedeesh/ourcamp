import type { UserId } from "../domain/types.ts";
import type { JoinRequest, LinkStatus, MemberLevel, ParticipantsUpdate, VoiceEngine } from "./engine.ts";

/**
 * Browser-only stand-in for the native engine, used when the UI runs outside Tauri
 * (`pnpm --filter @ourcamp/desktop dev`). Makes members "talk" in random turns so the
 * speaking ring can be designed without audio hardware. Produces no sound.
 */
export class DemoEngine implements VoiceEngine {
  #members: UserId[] = [];
  #timer: ReturnType<typeof setInterval> | null = null;
  readonly #listeners = new Set<(levels: readonly MemberLevel[]) => void>();
  readonly #participantListeners = new Set<(update: ParticipantsUpdate) => void>();
  readonly #linkListeners = new Set<(link: LinkStatus) => void>();
  readonly #selfId: UserId;
  #talking = new Map<UserId, number>();

  constructor(selfId: UserId) {
    this.#selfId = selfId;
  }

  joinChannel(request: JoinRequest): Promise<void> {
    this.#members = request.members.map((m) => m.userId);
    this.#talking.clear();
    this.#timer ??= setInterval(() => this.#tick(), 100);
    // The demo "room" holds exactly the people the camp says are there.
    this.#announce({
      selfId: this.#selfId,
      members: request.members.map((m) => ({ userId: m.userId, name: m.userId, micMuted: m.micMuted })),
    });
    // A good home connection, measured a moment after joining.
    setTimeout(() => {
      for (const l of this.#linkListeners) l({ quality: "excellent", rttMs: 10, reconnecting: false });
    }, 600);
    return Promise.resolve();
  }

  leaveChannel(): Promise<void> {
    this.#members = [];
    if (this.#timer !== null) clearInterval(this.#timer);
    this.#timer = null;
    this.#emit([]);
    this.#announce({ selfId: this.#selfId, members: [] });
    return Promise.resolve();
  }

  setVolume(): Promise<void> {
    return Promise.resolve();
  }

  setLocalMute(): Promise<void> {
    return Promise.resolve();
  }

  setMicMuted(): Promise<void> {
    return Promise.resolve();
  }

  /** The demo has no native window to open; `stream.html` shows the layout by itself. */
  watchStream(): Promise<void> {
    return Promise.resolve();
  }

  stopStream(): Promise<void> {
    return Promise.resolve();
  }

  /** The demo never goes on air: `stream-start.html` shows the layout by itself. */
  onStream(): () => void {
    return () => undefined;
  }

  /** A browser hears keys only in its own window. */
  onMuteKey(): () => void {
    return () => undefined;
  }

  setDeafened(): Promise<void> {
    return Promise.resolve();
  }

  onLevels(listener: (levels: readonly MemberLevel[]) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  onParticipants(listener: (update: ParticipantsUpdate) => void): () => void {
    this.#participantListeners.add(listener);
    return () => this.#participantListeners.delete(listener);
  }

  onLink(listener: (link: LinkStatus) => void): () => void {
    this.#linkListeners.add(listener);
    return () => this.#linkListeners.delete(listener);
  }

  onDisconnected(): () => void {
    // The demo room never drops anyone.
    return () => {};
  }

  #announce(update: ParticipantsUpdate): void {
    for (const l of this.#participantListeners) l(update);
  }

  #tick(): void {
    for (const id of this.#members) {
      const left = (this.#talking.get(id) ?? 0) - 1;
      if (left > 0) this.#talking.set(id, left);
      else if (Math.random() < 0.03) this.#talking.set(id, 8 + Math.floor(Math.random() * 20));
      else this.#talking.delete(id);
    }
    this.#emit(
      this.#members.map((userId) => {
        const speaking = this.#talking.has(userId);
        return { userId, speaking, levelDb: speaking ? -22 : -70 };
      }),
    );
  }

  #emit(levels: readonly MemberLevel[]): void {
    for (const l of this.#listeners) l(levels);
  }
}
