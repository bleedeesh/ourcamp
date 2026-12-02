import { tr } from "@ourcamp/ui/i18n.ts";

/** The longest name, as `MAX_NAME_CHARS` of `oc-proto`. */
export const MAX_NAME_CHARS = 32;

/** The same rule a camp applies (`clean_name` of `oc-proto`), or why not; `null` when fine. */
export function nameProblem(name: string): string | null {
  const trimmed = name.trim();
  if (trimmed === "") return tr("Введите имя", "Enter a name");
  if ([...trimmed].length > MAX_NAME_CHARS) return tr(`Не длиннее ${MAX_NAME_CHARS} символов`, `${MAX_NAME_CHARS} characters at most`);
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) return tr("Без управляющих символов", "No control characters");
  return null;
}

/** Whether there is something to save: a fitting name that differs from the saved one. */
export function canSaveName(name: string, saved: string): boolean {
  return nameProblem(name) === null && name.trim() !== saved;
}
