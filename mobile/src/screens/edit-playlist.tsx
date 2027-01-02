import { createMemo, createResource, createSignal, Show } from "solid-js";
import { core, type CoverChange, type Playlist, type Track } from "../core";
import { t } from "../i18n";
import { asksFirst } from "../state/router";
import { edited } from "../state/playlists";
import { toast } from "../state/toasts";
import { playlistTrouble } from "../state/trouble";
import { Empty, IconButton, Loading, Trouble } from "../ui/controls";
import { Cover } from "../ui/cover";
import { Icon } from "../ui/icon";
import { Page } from "../ui/page";
import { reorder } from "../ui/reorder";
import { Rows } from "../ui/rows";
import { confirm } from "../ui/sheet";

const ROW = 60;
/** The longer side of a picture that is sent as a cover. */
const PICTURE = 1000;
/** How long a row that is taken out takes to leave, in milliseconds. */
const LEAVING = 220;

/** A row of the editor. The same song may be there twice, and each of them is a row of its own. */
interface Line { track: Track }

/** Changes what a playlist is called, its cover, and which songs it has in which order. Nothing is
 *  sent before the listener saves. */
export function EditPlaylist(props: { provider: string; id: string; seed: Playlist }) {
  const { rights } = props.seed;
  const [read, { refetch }] = createResource(async () => {
    const tracks = rights.songs || rights.order ? await core.playlistTracks(props.provider, props.id) : [];
    setLines(tracks.map((track) => ({ track })));
    setSeen(tracks.map((track) => track.id));
    return tracks;
  });
  /** The songs as the service has them, which what is sent is measured against. */
  const [seen, setSeen] = createSignal<string[]>([]);
  /** Whether a change broke off, so the service may have taken a part of it. */
  let unsure = false;
  const [lines, setLines] = createSignal<Line[]>([]);
  const [named, setNamed] = createSignal(props.seed.name);
  const [name, setName] = createSignal(props.seed.name);
  const [cover, setCover] = createSignal<CoverChange>("Keep");
  const [preview, setPreview] = createSignal(props.seed.cover);
  const [busy, setBusy] = createSignal(false);

  const wanted = createMemo(() => lines().map((line) => line.track.id));
  const rearranged = () => wanted().length !== seen().length || wanted().some((id, at) => id !== seen()[at]);
  const renamed = () => name().trim() !== named() && name().trim() !== "";
  const changed = () => renamed() || cover() !== "Keep" || rearranged();

  const leave = asksFirst(() => changed() || busy(), () => {
    if (busy()) return;
    confirm(t("mobile-edit-discard-title"), t("mobile-edit-discard-detail"), t("mobile-edit-discard"), leave);
  });

  /** Reads the songs again and keeps the draft, without what is gone and with what came in meanwhile. */
  const catchUp = async () => {
    const tracks = await core.playlistTracks(props.provider, props.id);
    const [before, now] = [new Set(seen()), new Set(tracks.map((track) => track.id))];
    setLines((lines) => [
      ...lines.filter((line) => now.has(line.track.id)),
      ...tracks.filter((track) => !before.has(track.id)).map((track) => ({ track })),
    ]);
    setSeen(tracks.map((track) => track.id));
    unsure = false;
  };

  const save = async () => {
    setBusy(true);
    try {
      if (renamed() || cover() !== "Keep") {
        const sent = name().trim();
        await core.editPlaylist(props.provider, props.id, renamed() ? sent : null, cover());
        // What is through is not sent again when the songs fail after it.
        if (sent) setNamed(sent);
        setCover("Keep");
        edited();
      }
      if (unsure) await catchUp();
      if (rearranged()) {
        const left = new Set(wanted());
        const removed = [...new Set(seen())].filter((id) => !left.has(id));
        unsure = true;
        await core.arrangePlaylist(props.provider, props.id, seen(), removed, wanted());
      }
      toast(t("toast-playlist-updated"));
      edited();
      leave();
    } catch (error) {
      if (unsure) edited();
      toast(playlistTrouble(error), { failed: true });
      setBusy(false);
    }
  };

  const places = reorder({
    row: ROW, count: () => lines().length, at: (index) => lines()[index],
    move: (from, to) => setLines((lines) => {
      const moved = [...lines];
      moved.splice(to, 0, ...moved.splice(from, 1));
      return moved;
    }),
  });
  /** The song on its way out. A service takes out every copy of a song at once, so all of them go. */
  const [leaving, setLeaving] = createSignal<string | null>(null);
  const gone = createMemo(() => lines().flatMap((line, at) => (line.track.id === leaving() ? [at] : [])));
  const remove = (id: string) => {
    if (leaving() !== null || places.carried()) return;
    setLeaving(id);
    setTimeout(() => {
      setLines((lines) => lines.filter((line) => line.track.id !== id));
      setLeaving(null);
    }, LEAVING);
  };
  /** Whether a row is still on its way to where it was put, or out. */
  const settling = () => leaving() !== null || places.carried() !== null;
  const moved = (index: number) => {
    const before = gone().filter((at) => at < index).length;
    return before ? `translateY(${-before * ROW}px)` : places.row(index).moved;
  };

  let picker!: HTMLInputElement;
  const pick = async () => {
    const file = picker.files?.[0];
    picker.value = "";
    if (!file || busy()) return;
    try {
      const { bytes, address } = await picture(file);
      if (busy()) return;
      setCover({ Replace: { image: bytes } });
      setPreview(address);
    } catch {
      toast(t("playlist-cover-not-a-picture"), { failed: true });
    }
  };

  return (
    <Page title={t("playlist-edit-title")} end={
      <button class="bar-button press" disabled={!changed() || busy() || settling() || !name().trim()} onClick={() => void save()}>{t("common-save")}</button>
    }>
      {/* What is being sent does not change under way. */}
      <div inert={busy()}>
      <div class="edit-head">
        <button class="edit-cover press" disabled={!rights.cover} aria-label={t("playlist-cover-choose")} onClick={() => picker.click()}>
          <Show when={preview()?.startsWith("data:")} fallback={<Cover address={preview()} icon="list-music" eager />}>
            <div class="cover"><img class="shown" src={preview()!} alt="" /></div>
          </Show>
          <Show when={rights.cover}><span class="edit-badge"><Icon name="image" size={14} /></span></Show>
        </button>
        <input ref={picker} type="file" accept="image/*" hidden onChange={() => void pick()} />
        <div class="grow">
          <label class="field"><input value={name()} disabled={!rights.edit} placeholder={t("playlist-name-placeholder")} aria-label={t("playlist-name-placeholder")}
            enterkeyhint="done" onInput={(event) => setName(event.currentTarget.value)} onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()} /></label>
          <Show when={rights.coverOff && preview()}>
            <button class="dim small link edit-off" onClick={() => { setCover("Remove"); setPreview(null); }}>{t("playlist-cover-remove")}</button>
          </Show>
        </div>
      </div>
      <Show when={rights.songs || rights.order}>
        <Show when={!read.error} fallback={<Trouble error={read.error} retry={() => void refetch()} />}>
          <Show when={read.latest} fallback={<Loading />}>
            <p class="dim small edit-hint">{t(rights.order ? "mobile-edit-hint" : "toast-playlist-reorder-unsupported")}</p>
            <Show when={lines().length} fallback={<Empty icon="list-music" text={t("mobile-edit-empty")} />}>
              <div classList={{ parting: settling() }} class="editing">
                <Rows each={lines()} height={ROW} held={places.carried()?.from}>
                  {(line, index) => (
                    <div class="row" classList={{ carried: places.row(index).carried, landing: places.row(index).landing, gone: gone().includes(index) }} style={{ transform: moved(index) }}>
                      <Show when={rights.songs && line.track.id}>
                        <IconButton icon="minus" size={16} class="take-out" label={t("mobile-edit-remove", { name: line.track.name })} onClick={() => remove(line.track.id)} />
                      </Show>
                      <div class="thumb"><Cover address={line.track.cover} /></div>
                      <div class="grow">
                        <div class="name clip">{line.track.name}</div>
                        <div class="line dim clip">{line.track.artists}</div>
                      </div>
                      <Show when={rights.order}><places.Handle index={index} /></Show>
                    </div>
                  )}
                </Rows>
              </div>
            </Show>
          </Show>
        </Show>
      </Show>
      </div>
    </Page>
  );
}

/** A picture of the phone made small enough to send, with an address to show it by. */
async function picture(file: File): Promise<{ bytes: number[]; address: string }> {
  const drawn = await createImageBitmap(file);
  const scale = Math.min(1, PICTURE / Math.max(drawn.width, drawn.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(drawn.width * scale);
  canvas.height = Math.round(drawn.height * scale);
  canvas.getContext("2d")!.drawImage(drawn, 0, 0, canvas.width, canvas.height);
  drawn.close();
  const address = canvas.toDataURL("image/jpeg", 0.9);
  const bytes = Array.from(atob(address.slice(address.indexOf(",") + 1)), (letter) => letter.charCodeAt(0));
  return { bytes, address };
}
