// Changes of the listener's playlists that more than one page cares about.
import { createSignal } from "solid-js";
import { core, type Playlist } from "../core";

/** Counts the playlists that were edited, for an open page to read its own again. */
export const [edits, setEdits] = createSignal(0);
export const edited = () => setEdits((count) => count + 1);

/** Whether there is anything about a playlist to edit. */
export const editable = ({ rights }: Playlist) => rights.edit || rights.songs || rights.order || rights.cover;

let line: Promise<unknown> = Promise.resolve();
/** Adds songs to a playlist. The core makes one change at a time, so quick taps wait in line. */
export function addSongs(provider: string, id: string, ids: string[]): Promise<void> {
  const added = line.then(() => core.addToPlaylist(provider, id, ids)).then(() => void edited());
  line = added.catch(() => {});
  return added;
}
