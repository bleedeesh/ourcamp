import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { subscribe } from "@ourcamp/ui/tauri-events.ts";
import {
  fitRows,
  overlayPeople,
  ownSpeaking,
  PREFS_EVENT,
  SELF_EVENT,
  SENDING_EVENT,
  sendingText,
  signalBars,
  signalText,
  type Corner,
  type OverlayNow,
  type OverlayPrefs,
  type OwnVoice,
  type SendingNow,
} from "../../domain/overlay.ts";
import type { CampApi } from "../../engine/camp-api.ts";
import { DEMO_SELF_ID } from "../../domain/demo-camp.ts";
import { DemoCampApi } from "../../engine/demo-camp-api.ts";
import { DemoEngine } from "../../engine/demo-engine.ts";
import type { LinkStatus, MemberLevel, ParticipantsUpdate, VoiceEngine } from "../../engine/engine.ts";
import { TauriCampApi } from "../../engine/tauri-camp-api.ts";
import { isTauri, TauriEngine } from "../../engine/tauri-engine.ts";
import { Avatar } from "../Avatar.tsx";
import { AvatarSourceContext } from "../avatar-url.ts";
import { useCampAvatars, useCampNow } from "../use-camp-now.ts";
import { tr } from "@ourcamp/ui/i18n.ts";

const api: CampApi = isTauri() ? new TauriCampApi() : new DemoCampApi();
const engine: VoiceEngine = isTauri() ? new TauriEngine() : new DemoEngine(DEMO_SELF_ID);

/** A browser has no Rust: the layout with a stream going, for the demo. */
const DEMO_NOW: OverlayNow = {
  corner: "topRight",
  hidePeople: false,
  own: { micMuted: false, deafened: false },
  streaming: true,
  participants: {
    selfId: "dima",
    members: [
      { userId: "artem", name: "Артём", micMuted: false },
      { userId: "lena", name: "Лена", micMuted: false },
      { userId: "max", name: "Макс", micMuted: true },
    ],
  },
  link: { quality: "good", rttMs: 38, reconnecting: false },
};

/** The overlay (ADR-0101): who is in your channel and who speaks, your microphone and sound, your stream. */
export function OverlayApp() {
  const camp = useCampNow(api);
  const avatars = useCampAvatars(api, camp.id);
  const [corner, setCorner] = useState<Corner>("topRight");
  const [hidePeople, setHidePeople] = useState(false);
  const [own, setOwn] = useState<OwnVoice>({ micMuted: false, deafened: false });
  const [participants, setParticipants] = useState<ParticipantsUpdate | null>(null);
  const [levels, setLevels] = useState<readonly MemberLevel[]>([]);
  const [link, setLink] = useState<LinkStatus | null>(null);
  const [streaming, setStreaming] = useState(false);
  const [sending, setSending] = useState<SendingNow | null>(null);

  useEffect(() => {
    const take = (now: OverlayNow) => {
      setCorner(now.corner);
      setHidePeople(now.hidePeople);
      setOwn(now.own);
      setStreaming(now.streaming);
      // An event may have come first: it is newer.
      setParticipants((p) => p ?? now.participants);
      setLink((l) => l ?? now.link);
    };
    const stops = [
      engine.onParticipants(setParticipants),
      engine.onLevels(setLevels),
      engine.onLink(setLink),
      engine.onStream((stream) => {
        setStreaming(stream.live);
        if (!stream.live) setSending(null);
      }),
    ];
    if (isTauri()) {
      stops.push(
        subscribe<OwnVoice>(SELF_EVENT, setOwn),
        subscribe<SendingNow | null>(SENDING_EVENT, setSending),
        subscribe<OverlayPrefs>(PREFS_EVENT, (prefs) => {
          setCorner(prefs.corner);
          setHidePeople(prefs.hidePeople);
        }),
      );
      void invoke<OverlayNow>("overlay_now").then(take, () => {});
    } else {
      take(DEMO_NOW);
      setSending({ height: 1080, fps: 60 });
      // The demo engine makes the people talk in turns.
      const members = DEMO_NOW.participants?.members ?? [];
      void engine.joinChannel({
        campId: "vk",
        channelId: "lobby",
        members: members.map((m) => ({ userId: m.userId, volume: 100, muted: false, micMuted: m.micMuted })),
      });
    }
    return () => {
      for (const stop of stops) stop();
    };
  }, []);

  const people = useMemo(() => overlayPeople(participants, levels, camp.state, own), [participants, levels, camp.state, own]);
  const rows = fitRows(hidePeople ? [] : people);
  const talking = ownSpeaking(participants, levels, own);
  const bars = signalBars(link);

  return (
    <AvatarSourceContext.Provider value={avatars}>
      <div className="overlay" data-corner={corner}>
        <div className="overlay__card">
          <div className="overlay__self">
            <span
              className="overlay__state"
              data-off={own.micMuted || undefined}
              data-speaking={talking || undefined}
              aria-label={own.micMuted ? tr("Микрофон выключен", "Mic muted") : tr("Микрофон включён", "Mic on")}
            >
              <Icon name={own.micMuted ? "micOff" : "mic"} size={14} />
            </span>
            <span className="overlay__state" data-off={own.deafened || undefined} aria-label={own.deafened ? tr("Звук выключен", "Deafened") : tr("Звук включён", "Sound on")}>
              <Icon name={own.deafened ? "headphonesOff" : "headphones"} size={14} />
            </span>
            {streaming && (
              <span className="overlay__stream">
                <span className="overlay__live">LIVE</span>
                <span className="overlay__bars" data-bars={bars} role="img" aria-label={signalText(link)}>
                  <i />
                  <i />
                  <i />
                </span>
                <span className="overlay__numbers">{sendingText(sending)}</span>
              </span>
            )}
          </div>
          {rows.shown.map((row) => (
            <div key={row.person.id} className="overlay__person" data-speaking={row.speaking || undefined}>
              <Avatar member={row.person} size={22} speaking={row.speaking} />
              <span className="overlay__name">{row.person.name}</span>
              {row.micMuted && <Icon name="micOff" size={12} />}
            </div>
          ))}
          {rows.more > 0 && <div className="overlay__more">{tr(`и ещё ${rows.more}`, `and ${rows.more} more`)}</div>}
        </div>
      </div>
    </AvatarSourceContext.Provider>
  );
}
