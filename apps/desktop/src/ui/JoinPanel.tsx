import { useEffect, useRef, type FormEvent } from "react";
import { campfires, campShort } from "../domain/camps.ts";
import { avatarColor } from "../domain/roster.ts";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";
import { AvatarPicker } from "./AvatarPicker.tsx";
import { useCamps, useCampsController } from "./camps-context.tsx";

/** "Войти по ссылке": paste an invite, see the camp it leads to, choose a name. */
export function JoinPanel() {
  const camps = useCampsController();
  const link = useCamps((s) => s.link);
  const name = useCamps((s) => s.name);
  const avatar = useCamps((s) => s.avatar);
  const check = useCamps((s) => s.check);
  const joining = useCamps((s) => s.joining);
  const joinError = useCamps((s) => s.joinError);
  const canJoin = useCamps(() => camps.canJoin());
  const linkRef = useRef<HTMLInputElement>(null);

  useEffect(() => linkRef.current?.focus(), []);

  const paste = async () => {
    try {
      const text = await navigator.clipboard.readText();
      void camps.setLink(text);
    } catch {
      // Clipboard access denied: fall back to Ctrl+V into the field.
      linkRef.current?.focus();
    }
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void camps.join();
  };

  return (
    <form className="join" onSubmit={submit} aria-labelledby="join-title">
      <div className="join__head">
        <button type="button" className="icon-button" aria-label={tr("Назад", "Back")} onClick={() => camps.cancelJoin()}>
          <Icon name="back" />
        </button>
        <h2 id="join-title" className="join__title">
          {tr("Войти по ссылке", "Join by link")}
        </h2>
      </div>

      <label className="field__label" htmlFor="join-link">
        {tr("Ссылка или код приглашения", "Invite link or code")}
      </label>
      <div className="field">
        <input
          id="join-link"
          ref={linkRef}
          className="field__input"
          value={link}
          onChange={(e) => void camps.setLink(e.target.value)}
          placeholder="ourcamp://…"
          spellCheck={false}
          autoComplete="off"
          aria-describedby="join-status"
          aria-invalid={check.state === "error" || undefined}
        />
        <button type="button" className="field__action" aria-label={tr("Вставить ссылку из буфера", "Paste the link from the clipboard")} onClick={() => void paste()}>
          <Icon name="paste" size={18} />
        </button>
      </div>

      <div id="join-status" className="join__status" aria-live="polite">
        {check.state === "checking" && <p className="join__hint">{tr("Проверяем сервер…", "Checking the server…")}</p>}
        {check.state === "error" && <p className="join__error">{check.message}</p>}
        {check.state === "ok" && (
          <div className="camp-card">
            <span className="camp-card__badge" style={{ background: avatarColor(check.preview.name) }}>
              {campShort(check.preview.name)}
            </span>
            <span className="camp-card__text">
              <span className="camp-card__name">{check.preview.name}</span>
              <span className="camp-card__sub">{campfires(check.preview.channels)}</span>
              {/* Admin keys are retired (ADR-0026): roles come from the server window. */}
              {check.preview.kind === "open" &&
                (check.preview.usable ? (
                  <span className="camp-card__sub">{tr("Открытый сервер — приглашение не нужно", "Open server — no invite needed")}</span>
                ) : (
                  <span className="join__error">
                    {tr(
                      "Сервер пускает только по приглашению — попросите ссылку-приглашение",
                      "This server is invite-only — ask for an invite link",
                    )}
                  </span>
                ))}
              {check.preview.kind === "claim" && (
                <span className="join__error">
                  {tr(
                    "Ключ админа больше не действует — попросите ссылку для друзей, роль выдаст владелец сервера",
                    "Admin keys no longer work — ask for the link for friends, the server owner will give you a role",
                  )}
                </span>
              )}
            </span>
          </div>
        )}
      </div>

      <AvatarPicker name={name} avatar={avatar} onChange={(picture) => camps.setAvatar(picture)} />

      <label className="field__label" htmlFor="join-name">
        {tr("Как вас называть", "What should we call you")}
      </label>
      <div className="field">
        <input
          id="join-name"
          className="field__input"
          value={name}
          onChange={(e) => camps.setName(e.target.value)}
          placeholder={tr("Имя на сервере", "Your name on the server")}
          maxLength={32}
          autoComplete="nickname"
        />
      </div>

      {joinError && (
        <p className="join__error" role="alert">
          {joinError}
        </p>
      )}

      <button type="submit" className="primary-button" aria-disabled={!canJoin || undefined} disabled={!canJoin}>
        {joining ? tr("Входим…", "Joining…") : tr("Войти на сервер", "Join the server")}
      </button>
      <p className="join__hint">
        {tr(
          "Ссылку присылает тот, у кого запущен сервер. Вставьте её целиком.",
          "The link comes from whoever runs the server. Paste all of it.",
        )}
      </p>
    </form>
  );
}
