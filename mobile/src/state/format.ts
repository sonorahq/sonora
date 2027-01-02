import type { Album, Playlist, ReleaseKind, Track } from "../core";
import { number, t } from "../i18n";

/** A length or a position as a clock shows it. */
export function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const two = (value: number) => String(value).padStart(2, "0");
  return h ? `${h}:${two(m)}:${two(s)}` : `${m}:${two(s)}`;
}

/** The length of a whole collection. */
export function runtime(tracks: Track[]): string {
  const seconds = Math.round(tracks.reduce((sum, track) => sum + track.durationMs, 0) / 1000);
  const [hours, minutes] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60];
  return hours ? t("runtime-hours", { hours, minutes }) : t("runtime-minutes", { minutes, seconds: seconds % 60 });
}

export const releaseKind = (kind: ReleaseKind) => t(`release-${kind.toLowerCase()}`);
export const albumLine = (album: Album) =>
  [releaseKind(album.kind), album.year > 0 ? String(album.year) : ""].filter(Boolean).join(" · ");
export const playlistLine = (playlist: Playlist) =>
  playlist.owner || t("count-tracks", { count: playlist.trackCount });
export const counted = (key: string, count: number) => t(key, { count, value: number(count), shown: number(count) });
export const megabytes = (bytes: number) =>
  bytes >= 1e9 ? t("unit-gb", { value: (bytes / 1e9).toFixed(1) }) : t("unit-mb", { value: String(Math.round(bytes / 1e6)) });

/** When something was played, as near as a glance wants it. */
export function when(seconds: number): string {
  const date = new Date(seconds * 1000);
  const ago = (Date.now() - date.getTime()) / 60000;
  const time = date.toLocaleTimeString(document.documentElement.lang, { hour: "numeric", minute: "2-digit" });
  if (ago < 1) return t("date-just-now");
  if (ago < 2) return t("date-minute-ago");
  if (ago < 60) return t("date-minutes-ago", { count: Math.floor(ago) });
  const day = (from: Date) => new Date(from).setHours(0, 0, 0, 0);
  const days = Math.round((day(new Date()) - day(date)) / 86400000);
  if (days === 0) return t("date-today", { time });
  if (days === 1) return t("date-yesterday", { time });
  return t("date-time", { date: date.toLocaleDateString(document.documentElement.lang, { month: "short", day: "numeric" }), time });
}
