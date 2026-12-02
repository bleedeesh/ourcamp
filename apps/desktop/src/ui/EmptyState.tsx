import { Campfire } from "@ourcamp/ui/Campfire.tsx";
import { Icon } from "@ourcamp/ui/Icon.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";
import { useCampsController } from "./camps-context.tsx";

/** First run: no camps yet (mockup screen 3). */
export function EmptyState() {
  const camps = useCampsController();
  return (
    <section className="empty" aria-labelledby="empty-title">
      <Campfire size={72} />
      <h2 id="empty-title" className="empty__title">
        {tr("Пока ни одного сервера", "No servers yet")}
      </h2>
      <p className="empty__text">
        {tr(
          "Создайте свой и позовите друзей или войдите по ссылке-приглашению.",
          "Create your own and invite friends, or join with an invite link.",
        )}
      </p>
      <button type="button" className="primary-button" onClick={() => camps.openJoin()}>
        <Icon name="link" size={18} />
        {tr("Войти по ссылке", "Join by link")}
      </button>
      <button type="button" className="wide-button" onClick={() => void camps.openServerPage()}>
        <Icon name="plus" size={18} />
        {tr("Создать свой сервер", "Create your own server")}
      </button>
    </section>
  );
}
