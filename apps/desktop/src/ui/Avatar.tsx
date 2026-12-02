import type { AvatarPerson } from "../domain/types.ts";
import { useAvatarUrl } from "./avatar-url.ts";

/** A round avatar: the member's picture, or their initial on their colour. */
export function Avatar({ member, size, speaking }: { member: AvatarPerson; size: number; speaking: boolean }) {
  const picture = useAvatarUrl(member.id, member.avatar);
  return (
    <span
      className="avatar"
      data-speaking={speaking || undefined}
      // No colour under a picture: it would show through the circle's smoothed edge as a fringe.
      style={{ width: size, height: size, background: picture === null ? member.color : undefined, fontSize: Math.round(size * 0.46) }}
    >
      {picture === null ? member.name.slice(0, 1) : <img className="avatar__picture" src={picture} alt="" draggable={false} />}
    </span>
  );
}
