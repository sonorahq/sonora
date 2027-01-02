import { createMemo, createResource, For, Show, type JSX } from "solid-js";
import { phone } from "../bridge";
import { core, type SongDetail } from "../core";
import { number, t } from "../i18n";
import { trackMenu } from "../shell/menus";
import { clock, when } from "../state/format";
import { player } from "../state/player";
import { open } from "../state/router";
import { Button, IconButton, Loading, Trouble } from "../ui/controls";
import { Cover } from "../ui/cover";
import { Hero } from "../ui/hero";
import { Page } from "../ui/page";
import { TrackList } from "../ui/rows";
import type { Opened } from "./album";

function released(detail: SongDetail): string {
  const date = detail.released;
  if (!date) return "";
  if (!date.month) return String(date.year);
  return new Date(date.year, date.month - 1, date.day ?? 1).toLocaleDateString(document.documentElement.lang,
    { year: "numeric", month: "long", day: date.day ? "numeric" : undefined });
}

/** Everything known about a song. */
export function Song(props: Opened) {
  const [kept] = createResource(() => core.keptSong(props.provider, props.id));
  const [read, { refetch }] = createResource(() => core.song(props.provider, props.id));
  const detail = () => (read.error ? undefined : read.latest) ?? kept.latest?.detail ?? undefined;
  const song = () => detail()?.track ?? kept.latest?.track;
  const later = <T,>(ask: () => Promise<T>) => createResource(() => read.state === "ready", () => ask().catch(() => null))[0];
  const people = later(() => core.songPeople(props.provider, props.id));
  const notes = later(() => core.songNotes(props.provider, props.id));
  const similar = later(() => core.similarSongs(props.provider, props.id));
  const listening = later(() => core.songListening(props.provider, props.id));

  const facts = createMemo(() => {
    const one = detail();
    if (!one) return [];
    return ([
      ["column-length", clock(one.track.durationMs)],
      ["column-year", released(one)],
      ["column-genre", one.kinds.join(", ")],
      ["song-tempo", one.tempo ? `${Math.round(one.tempo)} BPM` : ""],
      ["song-album-artist", one.albumArtist !== one.track.artists ? one.albumArtist : ""],
      ["song-label", one.label ?? notes()?.label],
      ["song-language", one.languages.join(", ")],
      ["song-position", one.track.trackNumber ? String(one.track.trackNumber) : ""],
    ] as [string, string | null | undefined][]).filter(([, value]) => value) as [string, string][];
  });
  const Part = (props: { title: string; children: JSX.Element }) => <><h2 class="section">{props.title}</h2>{props.children}</>;
  return (
    <Page title={song()?.name ?? props.name ?? ""} end={<Show when={song()}><IconButton icon="ellipsis" label={t("common-more")} class="disc" onClick={() => trackMenu(song()!)} /></Show>} hero={
      <Hero cover={detail()?.cover ?? song()?.cover ?? props.cover} icon="music" title={song()?.name ?? props.name ?? ""} lines={
        <p class="names">
          <For each={song()?.artistRefs}>
            {(artist, index) => <>{index() > 0 && ", "}<button disabled={!artist.id} onClick={() => open({ at: "artist", provider: props.provider, id: artist.id!, name: artist.name })}>{artist.name}</button></>}
          </For>
        </p>
      } actions={
        <div class="actions">
          <button class="button primary press" disabled={!song()} onClick={() => void player.play([song()!], 0)}>{t("common-play")}</button>
          <Show when={song()?.albumId}>
            <Button label={t("song-view-album")} onClick={() => open({ at: "album", provider: props.provider, id: song()!.albumId!, name: song()!.album, cover: song()!.cover })} />
          </Show>
        </div>
      } />
    }>
      <Show when={detail()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={() => void refetch()} /></Show>}>
        <dl class="facts"><For each={facts()}>{([key, value]) => <div><dt class="dim">{t(key)}</dt><dd>{value}</dd></div>}</For></dl>
        <Show when={detail()!.plays}><p class="inset dim">{t("song-streams-count", { count: detail()!.plays!, shown: number(detail()!.plays!), value: number(detail()!.plays!) })}</p></Show>
        <Show when={listening()?.plays}>
          <Part title={t("song-yours")}>
            <p class="inset">{t("song-yours-plays", { count: listening()!.plays })}<Show when={listening()!.lastPlayed}> · {when(listening()!.lastPlayed!)}</Show></p>
          </Part>
        </Show>
        <Show when={notes()?.description.length}>
          <Part title={t("song-description")}>
            <p class="inset reading">
              <For each={notes()!.description}>
                {(part) => "Text" in part ? part.Text.text
                  : "Link" in part ? <button class="link" onClick={() => void phone.openUrl(part.Link.url)}>{part.Link.text}</button>
                  : <button class="link" onClick={() => void player.play([song()!], 0).then(() => player.seek(part.Moment.atMs))}>{part.Moment.text}</button>}
              </For>
            </p>
          </Part>
        </Show>
        <Show when={people()?.credits.length}>
          <Part title={t("song-credits")}>
            <For each={people()!.credits}>
              {(group) => (
                <For each={group.people}>
                  {(person) => (
                    <button class="row" disabled={!person.artistId} onClick={() => open({ at: "artist", provider: props.provider, id: person.artistId!, name: person.name, cover: person.cover })}>
                      <div class="thumb"><Cover address={person.cover} icon="user-round" round /></div>
                      <div class="grow"><div class="name clip">{person.name}</div><div class="line dim clip">{group.roles.map(role).join(", ")}</div></div>
                    </button>
                  )}
                </For>
              )}
            </For>
          </Part>
        </Show>
        <Show when={similar()?.length}><Part title={t("song-similar")}><TrackList tracks={similar()!} /></Part></Show>
        <Show when={detail()!.copyright}><p class="sum dim">{t("song-copyright", { notice: detail()!.copyright! })}</p></Show>
      </Show>
    </Page>
  );
}

/** A role by its translated name, or as the service wrote it. */
function role(name: string): string {
  const key = `song-role-${name.trim().toLowerCase().replaceAll(" ", "-")}`;
  return KNOWN.has(key) ? t(key) : name;
}
const KNOWN = new Set(("main-artist featured-artist performer remixer actor conductor orchestra composer lyricist writer arranger producer "
  + "co-producer mixing-engineer mastering-engineer recording-engineer engineer publisher assistant-engineer executive-producer vocalist "
  + "background-vocalist programmer soloist choir chorus-master concertmaster").split(" ").map((name) => `song-role-${name}`));
