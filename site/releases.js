// Which file of a GitHub release is which download on the page (ADR-0096).
// Names come from the release workflow (ADR-0085): OurCamp-<version>-windows-x64.exe and so on.

/** @typedef {{ name: string, size: number, browser_download_url: string }} Asset */
/** @typedef {{ url: string, size: number }} Download */

const KINDS = /** @type {const} */ ({
  app: /^OurCamp-(\d+\.\d+\.\d+)-windows-x64\.exe$/,
  // One app for Apple silicon and Intel (ADR-0124).
  appMac: /^OurCamp-(\d+\.\d+\.\d+)-macos\.dmg$/,
  serverWindows: /^OurCamp-Server-(\d+\.\d+\.\d+)-windows-x64\.exe$/,
  serverLinuxX64: /^OurCamp-Server-(\d+\.\d+\.\d+)-linux-x64\.tar\.gz$/,
  serverLinuxArm64: /^OurCamp-Server-(\d+\.\d+\.\d+)-linux-arm64\.tar\.gz$/,
});

/**
 * The downloads of a release from `GET /repos/{owner}/{repo}/releases/latest`.
 * A kind without its file is left out, so the page keeps that link on the releases page.
 *
 * @param {{ tag_name?: string, assets?: Asset[] }} release
 * @returns {{ version: string | null, files: Partial<Record<keyof typeof KINDS, Download>> }}
 */
export function pickDownloads(release) {
  const version = /^v(\d+\.\d+\.\d+)$/.exec(release.tag_name ?? "")?.[1] ?? null;
  /** @type {Partial<Record<keyof typeof KINDS, Download>>} */
  const files = {};
  if (version === null) return { version, files };
  for (const asset of release.assets ?? []) {
    for (const [kind, pattern] of Object.entries(KINDS)) {
      // A file of another version in the same release would be a mistake of the release, not a download.
      if (pattern.exec(asset.name)?.[1] === version) {
        files[/** @type {keyof typeof KINDS} */ (kind)] = { url: asset.browser_download_url, size: asset.size };
      }
    }
  }
  return { version, files };
}

/**
 * A size in megabytes the way the page shows it: "24 MB" / "24 МБ".
 *
 * @param {number} bytes
 * @param {"en" | "ru"} lang
 */
export function megabytes(bytes, lang) {
  return `${Math.max(1, Math.round(bytes / 1_000_000))} ${lang === "ru" ? "МБ" : "MB"}`;
}
