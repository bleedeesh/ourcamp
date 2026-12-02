import { useEffect, useRef } from "react";
import { campShort } from "../domain/camps.ts";
import { avatarColor } from "../domain/roster.ts";
import type { Role } from "../domain/types.ts";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";
import { useCamps, useCampsController } from "./camps-context.tsx";
import { useVoice } from "./voice-context.tsx";

/** Your role in a camp, under its name in the switcher. */
function roleLabel(role: Role): string {
  switch (role) {
    case "admin":
      return tr("Вы админ", "You’re an admin");
    case "moderator":
      return tr("Вы модератор", "You’re a moderator");
    case "member":
      return tr("Участник", "Member");
  }
}

export function CampHeader() {
  const campsCtl = useCampsController();
  const camp = useVoice((s) => s.camp);
  const open = useCamps((s) => s.switcherOpen);
  const offline = useCamps((s) => s.offline);
  return (
    <div className="camp-header">
      <button
        type="button"
        className="camp-switcher"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => campsCtl.toggleSwitcher()}
      >
        <span className="camp-switcher__badge" style={{ background: camp.color }}>
          {camp.short}
        </span>
        <span className="camp-switcher__text">
          <span className="camp-switcher__name">{camp.name}</span>
          {/* The client keeps trying on its own (`Camps::follow`): say so, nothing to press (ADR-0086). */}
          {offline && (
            <span className="camp-switcher__offline" title={tr("Нет связи с сервером — переподключаемся сами", "Can’t reach the server — reconnecting on our own")}>
              {tr("нет связи, переподключаемся…", "no connection, reconnecting…")}
            </span>
          )}
        </span>
        <Icon name="chevron" size={16} className="camp-switcher__chevron" />
      </button>
      {open && <CampMenu />}
    </div>
  );
}

/** Mockup screen 8: joined camps, invite, join another. */
function CampMenu() {
  const campsCtl = useCampsController();
  const camps = useCamps((s) => s.camps);
  const currentId = useCamps((s) => s.currentId);
  const leaveAsk = useCamps((s) => s.leaveAsk);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") campsCtl.closeSwitcher();
    };
    const onPointer = (e: PointerEvent) => {
      const target = e.target as Element | null;
      // The switcher button toggles the menu itself.
      if (ref.current && !ref.current.contains(target) && !target?.closest(".camp-switcher")) campsCtl.closeSwitcher();
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onPointer);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onPointer);
    };
  }, [campsCtl, leaveAsk]);

  if (leaveAsk) {
    const name = camps.find((c) => c.id === currentId)?.name ?? "";
    return (
      <div ref={ref} className="camp-menu camp-menu--confirm" role="alertdialog" aria-labelledby="leave-title">
        <p id="leave-title" className="camp-menu__question">
          {tr(`Покинуть сервер «${name}»?`, `Leave the server “${name}”?`)}
        </p>
        <p className="camp-menu__hint">
          {tr(
            "Он пропадёт из списка, а вернуться можно будет только по новому приглашению.",
            "It will disappear from the list, and you can only come back with a new invite.",
          )}
        </p>
        <div className="camp-menu__actions">
          <button type="button" className="wide-button" onClick={() => campsCtl.cancelLeave()}>
            {tr("Отмена", "Cancel")}
          </button>
          <button type="button" className="wide-button wide-button--danger" onClick={() => void campsCtl.leave()}>
            {tr("Покинуть", "Leave")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div ref={ref} className="camp-menu" role="menu" aria-label={tr("Серверы", "Servers")}>
      {camps.map((c) => (
        <button
          key={c.id}
          type="button"
          role="menuitemradio"
          aria-checked={c.id === currentId}
          className="camp-menu__camp"
          onClick={() => void campsCtl.switchTo(c.id)}
        >
          <span className="camp-switcher__badge" style={{ background: avatarColor(c.id) }}>
            {campShort(c.name)}
          </span>
          <span className="camp-menu__text">
            <span className="camp-menu__name">{c.name}</span>
            <span className="camp-menu__sub">{roleLabel(c.role)}</span>
          </span>
          {c.id === currentId && <Icon name="check" size={18} className="camp-menu__check" />}
        </button>
      ))}
      <span className="camp-menu__sep" role="separator" />
      <button type="button" role="menuitem" className="menu-button" onClick={() => void campsCtl.copyInvite()}>
        <Icon name="copy" size={18} />
        {tr("Скопировать приглашение", "Copy invite")}
      </button>
      <button type="button" role="menuitem" className="menu-button" onClick={() => campsCtl.openJoin()}>
        <Icon name="link" size={18} />
        {tr("Войти по ссылке", "Join by link")}
      </button>
      <button type="button" role="menuitem" className="menu-button" onClick={() => void campsCtl.openServerPage()}>
        <Icon name="plus" size={18} />
        {tr("Создать свой сервер", "Create your own server")}
      </button>
      <span className="camp-menu__sep" role="separator" />
      <button type="button" role="menuitem" className="menu-button" data-danger onClick={() => campsCtl.askLeave()}>
        <Icon name="leave" size={18} />
        {tr("Покинуть сервер", "Leave the server")}
      </button>
    </div>
  );
}
