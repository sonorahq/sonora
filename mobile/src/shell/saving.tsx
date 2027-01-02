// Saving songs as files: where they go, and what the listener should know first.
import { createResource, createSignal, Show } from "solid-js";
import { phone, type SaveJob } from "../bridge";
import { core, type Track } from "../core";
import { t } from "../i18n";
import { downloadCollection, downloadTicks, type Progress } from "../state/downloads";
import { open } from "../state/router";
import { chooseFolder, folder, needsNoticeFor, readFolder, setNoticed } from "../state/saves";
import { toast } from "../state/toasts";
import { Button } from "../ui/controls";
import { DownloadMark } from "../ui/download";
import { Icon } from "../ui/icon";
import { raise, SheetRow } from "../ui/sheet";

/** Says once what songs of YouTube Music may be saved for. Only the button counts as read, so a sheet
 *  that was swiped away comes back before the first song is saved. */
export function savingNotice(then?: () => void) {
  raise((sheet) => (
    <div class="sheet-form">
      <Icon name="info" size={34} />
      <h2>{t("mobile-save-notice-title")}</h2>
      <p class="dim">{t("mobile-save-notice-detail")}</p>
      <ul class="reading">
        <li>{t("mobile-save-notice-premium")}</li>
        <li>{t("mobile-save-notice-bought")}</li>
      </ul>
      <p class="dim small">{t("mobile-save-notice-terms")}</p>
      <Button kind="primary" label={t("mobile-save-notice-accept")} onClick={() => { setNoticed(true); sheet.close(); then?.(); }} />
    </div>
  ));
}

type Wanted = Pick<SaveJob, "provider" | "kind" | "id" | "cover" | "name"> & { read: () => Promise<Pick<SaveJob, "tracks" | "artists" | "year">> };

/** Asks where to and saves. */
function save(wanted: Wanted): void {
  if (needsNoticeFor(wanted.provider)) return savingNotice(() => save(wanted));
  void readFolder();
  raise((sheet) => {
    const [busy, setBusy] = createSignal(false);
    const go = async () => {
      if (!folder() && !(await chooseFolder())) return;
      setBusy(true);
      try {
        const { provider, kind, id, cover, name } = wanted;
        const count = await phone.save({ provider, kind, id, cover, name, ...(await wanted.read()), note: t("mobile-save-note") });
        toast(count ? t("mobile-save-started", { count }) : t("toast-nothing-available"), { failed: !count });
        sheet.close();
      } catch {
        toast(t("toast-download-failed"), { failed: true });
        setBusy(false);
      }
    };
    return (
      <div class="sheet-form">
        <h2>{t("mobile-save")}</h2>
        <p class="dim">{t(wanted.kind === "Song" ? "mobile-save-song-detail" : "mobile-save-folder-detail", { name: wanted.name })}</p>
        <Show when={folder()}>
          <div class="bleed"><SheetRow icon={<Icon name="folder" size={21} />} label={folder()!.name} detail={t("mobile-save-change-folder")} onClick={() => void chooseFolder()} /></div>
        </Show>
        <Button kind="primary" disabled={busy()} label={t(folder() ? "mobile-save-start" : "mobile-save-choose-folder")} onClick={() => void go()} />
      </div>
    );
  });
}

export const saveTrack = (track: Track) =>
  save({ provider: track.provider, kind: "Song", id: track.id, cover: track.cover, name: track.name, read: async () => ({ tracks: [track], artists: null, year: null }) });

export const saveCollection = (provider: string, kind: "Album" | "Playlist", id: string, name: string, cover: string | null) =>
  save({ provider, kind, id, cover, name, read: async () => {
    if (kind === "Playlist") return { tracks: await core.playlistTracks(provider, id), artists: null, year: null };
    const { album, tracks } = await core.album(provider, id);
    return { tracks, artists: album.artists, year: album.year || null };
  } });

/** The two ways to keep a collection: inside Sonora, or as files anything plays. */
export function keepMenu(one: { provider: string; kind: "Album" | "Playlist"; id: string; name: string; cover: string | null; progress: Progress | null }) {
  raise((sheet) => {
    const then = (run: () => unknown) => () => { sheet.close(); void run(); };
    const [download] = createResource(downloadTicks, () => core.collectionDownload(one.provider, one.kind, one.id).catch(() => null));
    return (
      <>
        <h2 class="sheet-title">{one.name}</h2>
        <Show when={!download()} fallback={
          <SheetRow icon={<DownloadMark progress={{ state: download()!.state, share: download()!.share }} size={21} />} label={t(download()!.state === "Done" ? "menu-remove-download" : "downloads-cancel")}
            onClick={then(() => core.removeDownloadedCollection(one.provider, one.kind, one.id))} />
        }>
          <SheetRow icon={<DownloadMark progress={null} size={21} />} label={t("menu-download")} detail={t("mobile-download-hint")} onClick={then(() => downloadCollection(one.provider, one.kind, one.id, one.name))} />
        </Show>
        <SheetRow icon={<Icon name="smartphone" size={21} />} label={t("mobile-save")} detail={t("mobile-save-hint")} onClick={then(() => saveCollection(one.provider, one.kind, one.id, one.name, one.cover))} />
        <Show when={one.progress}>
          <SheetRow icon={<Icon name="list-music" size={21} />} label={t("mobile-downloads-open")} onClick={then(() => open({ at: "downloads" }))} />
        </Show>
      </>
    );
  });
}
