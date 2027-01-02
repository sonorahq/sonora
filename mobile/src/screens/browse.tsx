import { createEffect, createResource, createSignal, For, on, Show } from "solid-js";
import { core, type BrowseDetail } from "../core";
import { t, titled } from "../i18n";
import type { Place } from "../state/router";
import { Empty, Loading, Trouble } from "../ui/controls";
import { Page } from "../ui/page";
import { Card, Shelf } from "../ui/rows";
import { follow } from "./home";

/** A genre, the picks of the editors, or a shelf shown whole. */
export function Browse(props: Extract<Place, { at: "browse" }>) {
  const [detail, setDetail] = createSignal<BrowseDetail | null>(null);
  void core.keptBrowse(props.provider, props.page).then((kept) => !detail() && kept && setDetail(kept)).catch(() => {});
  const [read, { refetch }] = createResource(() => core.browse(props.provider, props.page, ({ value }) => setDetail(value)));
  createEffect(on(read, (found) => found && setDetail(found)));
  const nothing = () => !detail()?.shelves.some((shelf) => shelf.items.length) && !detail()?.featured.length;
  return (
    <Page title={detail()?.name || props.name}>
      <Show when={detail()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={() => void refetch()} /></Show>}>
        <Show when={detail()!.featured.length}>
          <div class="shelf-cards wide"><For each={detail()!.featured}>{(one) => <Card item={one.item} detail={one.badge} />}</For></div>
        </Show>
        {/* One shelf alone is the whole page, so it stands as a grid. */}
        <Show when={detail()!.shelves.length !== 1} fallback={
          <div class="grid"><For each={detail()!.shelves[0]?.items}>{(item) => <Card item={item} />}</For></div>
        }>
          <For each={detail()!.shelves}>
            {(shelf) => <Shelf title={titled(shelf.title)} items={shelf.items} onMore={shelf.more ? () => follow(props.provider, shelf.more!, titled(shelf.title)) : undefined} />}
          </For>
        </Show>
        <Show when={nothing() && !read.loading}><Empty icon="layout-grid" text={t("common-not-available")} /></Show>
      </Show>
    </Page>
  );
}
