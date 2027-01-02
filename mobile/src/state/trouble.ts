import type { CoreError, PlaylistError, SignInProblem } from "../core";
import { t } from "../i18n";

/** What a failed call says on a page: a title and what to do about it. */
export function trouble(error: unknown): { title: string; detail: string } {
  switch (error as CoreError) {
    case "Offline": return { title: t("trouble-offline"), detail: t("trouble-offline-detail") };
    case "Busy": return { title: t("trouble-busy"), detail: t("trouble-busy-detail") };
    case "Blocked": return { title: t("trouble-blocked"), detail: t("trouble-blocked-detail") };
    default: return { title: t("trouble-not-loaded"), detail: t("trouble-failed-detail") };
  }
}

/** What a playlist change that failed says. */
export function playlistTrouble(error: unknown): string {
  switch (error as PlaylistError) {
    case "Running": return t("toast-playlist-busy");
    case "SignedOut": return t("toast-playlist-signed-out");
    case "Offline": return t("toast-offline");
    case "PictureTooLarge": return t("playlist-cover-too-large");
    case "NotAPicture": return t("playlist-cover-not-a-picture");
    default: return t("toast-playlist-failed");
  }
}

/** What a sign-in that failed says, or nothing when the listener stopped it. */
export function signInTrouble(error: unknown): string | null {
  const problem: SignInProblem = typeof error === "object" && error && "SignIn" in error
    ? (error as { SignIn: { problem: SignInProblem } }).SignIn.problem
    : error === "Offline" ? "Network" : error === "Blocked" ? "Blocked" : "Refused";
  if (problem === "Cancelled") return null;
  // The text for a refusal names Spotify, which is not always the one that refused.
  return problem === "Refused" ? t("trouble-failed-detail") : t(`login-problem-${problem.toLowerCase()}`);
}
