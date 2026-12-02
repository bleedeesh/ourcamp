import { useEffect, useMemo, useState } from "react";
import type { CampApi, CampState } from "../engine/camp-api.ts";
import type { AvatarSource } from "./avatar-url.ts";

/**
 * The open camp and its latest snapshot, kept up by the camp's events, for a window other
 * than the main one (the viewer's, the overlay): names and avatars of the people it shows.
 */
export function useCampNow(api: CampApi): { readonly id: string | null; readonly state: CampState | null } {
  const [now, setNow] = useState<{ id: string | null; state: CampState | null }>({ id: null, state: null });
  useEffect(() => {
    let alive = true;
    const stop = api.onLive((live) => setNow({ id: live.campId, state: live.state }));
    void api.chatContext().then((context) => {
      if (alive && context) setNow({ id: context.camp.id, state: context.live?.state ?? null });
    });
    return () => {
      alive = false;
      stop();
    };
  }, [api]);
  return now;
}

/** Where the avatars of the open camp come from. */
export function useCampAvatars(api: CampApi, campId: string | null): AvatarSource | null {
  return useMemo<AvatarSource | null>(
    () => (campId === null ? null : (userId, hash) => api.avatar(campId, userId, hash)),
    [api, campId],
  );
}
