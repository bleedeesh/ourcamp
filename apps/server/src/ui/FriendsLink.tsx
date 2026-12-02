import { useEffect, useState, type FormEvent } from "react";
import { copyText } from "@ourcamp/ui/clipboard.ts";
import { Select } from "@ourcamp/ui/Select.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

import { addressEntries, addressHint, choiceFromValue, choiceValue, portsLine, type AddressChoice, type Reach } from "../address.ts";
import type { ServerApi } from "../api.ts";
import { useAction } from "./CampSettings.tsx";

/**
 * «Для друзей»: the link to send, and the address it carries (ADR-0037) — the local
 * network, a VPN like Radmin, the public address of a hosting server, or one's own
 * domain or IP. A new address restarts the camp: voice drops for a moment.
 */
export function FriendsLink({
  joinLink,
  openLink,
  open,
  reach,
  api,
}: {
  joinLink: string;
  openLink: string | null;
  open: boolean;
  reach: Reach;
  api: ServerApi;
}) {
  // Open (ADR-0040): the address alone is the link; otherwise the invite.
  const link = open && openLink !== null ? openLink : joinLink;
  const [entry, runEntry] = useAction();
  const [copied, setCopied] = useState<"idle" | "copied" | string>("idle");
  const [value, setValue] = useState(choiceValue(reach.choice));
  const [host, setHost] = useState(reach.choice.kind === "custom" ? reach.choice.host : "");
  const [error, run, clear] = useAction();

  // A restart or another window's change brings a new choice: follow it.
  useEffect(() => {
    setValue(choiceValue(reach.choice));
    if (reach.choice.kind === "custom") setHost(reach.choice.host);
  }, [reach.choice]);

  useEffect(() => {
    if (copied !== "copied") return;
    const timer = setTimeout(() => setCopied("idle"), 1500);
    return () => clearTimeout(timer);
  }, [copied]);

  const copy = () => {
    copyText(link).then(
      () => setCopied("copied"),
      (e: unknown) => setCopied(e instanceof Error ? e.message : String(e)),
    );
  };

  const apply = (choice: AddressChoice) => void run(() => api.setAddress(choice));

  const pick = (next: string) => {
    clear();
    setValue(next);
    // One's own address is typed first; the others apply at once.
    if (next !== "custom") apply(choiceFromValue(next, ""));
  };

  const saveHost = (e: FormEvent) => {
    e.preventDefault();
    apply({ kind: "custom", host: host.trim() });
  };

  const shown: Reach = { ...reach, choice: choiceFromValue(value, host) };
  const ports = portsLine(reach.ports);
  const hint = addressHint(shown);
  const editingHost = value === "custom";
  const hostChanged = reach.choice.kind !== "custom" || reach.choice.host !== host.trim();

  return (
    <section className="link">
      <div className="link__head">
        <span className="link__label">{tr("Для друзей", "For friends")}</span>
        <button type="button" className="link__copy" onClick={copy}>
          {copied === "copied" ? tr("Скопировано", "Copied") : tr("Скопировать", "Copy")}
        </button>
      </div>
      <code className="link__value">{link}</code>
      <span className="link__hint">
        {copied !== "idle" && copied !== "copied"
          ? copied
          : open
            ? tr("Без приглашения: по ней зайдёт любой, у кого она есть.", "No invite needed: anyone who has it can join.")
            : tr("Отправьте её тем, кого зовёте на сервер.", "Send it to the people you’re inviting to the server.")}
      </span>

      <div className="entry">
        <span id="friends-entry-label" className="address__label">
          {tr("Вход", "Joining")}
        </span>
        <span className="segmented" role="radiogroup" aria-labelledby="friends-entry-label">
          <button type="button" role="radio" aria-checked={!open} onClick={() => open && void runEntry(() => api.setOpen(false))}>
            {tr("По приглашению", "By invite")}
          </button>
          <button type="button" role="radio" aria-checked={open} onClick={() => !open && void runEntry(() => api.setOpen(true))}>
            {tr("Открытый", "Open")}
          </button>
        </span>
        <span className="address__hint">
          {open
            ? tr(
                "Зайдёт любой, у кого есть адрес. Мешающих — выгнать или запретить им говорить в меню человека.",
                "Anyone with the address can join. Troublemakers can be kicked or silenced from a person’s menu.",
              )
            : tr("Зайдут только те, кому вы дали ссылку-приглашение.", "Only people you gave the invite link can join.")}
        </span>
        {entry && <span className="name-edit__error">{entry}</span>}
      </div>

      <div className="address">
        <span id="friends-address-label" className="address__label">
          {tr("Адрес в ссылке", "Address in the link")}
        </span>
        <Select
          id="friends-address"
          labelledBy="friends-address-label"
          value={value}
          options={addressEntries(reach)}
          // Networks come and go (a VPN switched on): look again when the list opens.
          onOpen={() => void api.refreshAddresses()}
          onChange={pick}
        />
        {editingHost && (
          <form className="address__custom" onSubmit={saveHost}>
            <input
              className="name-edit__input"
              placeholder={tr("mycamp.duckdns.org или 85.12.34.56", "mycamp.duckdns.org or 85.12.34.56")}
              aria-label={tr("Свой адрес: домен или IP", "Custom address: domain or IP")}
              value={host}
              spellCheck={false}
              onChange={(e) => {
                clear();
                setHost(e.target.value);
              }}
            />
            <button type="submit" className="small-button small-button--accent" disabled={host.trim() === "" || !hostChanged}>
              {tr("Применить", "Apply")}
            </button>
          </form>
        )}
        {hint !== null && <span className="address__hint">{hint}</span>}
        {reach.note && <span className="address__note">{reach.note}</span>}
        {ports && (
          <span className={ports.warn ? "address__note" : "address__ports"} role="status">
            {ports.text}
          </span>
        )}
        {error && <span className="name-edit__error">{error}</span>}
        <span className="address__hint">
          {tr(
            "Смена адреса перезапускает сервер: разговор прервётся на пару секунд.",
            "Changing the address restarts the server: voice drops for a couple of seconds.",
          )}
        </span>
      </div>
    </section>
  );
}
