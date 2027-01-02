import { createEffect, createResource, createSignal, For, on, Show } from "solid-js";
import { core, type PeoplePage, type ProfileCircle, type ProfileDetail } from "../core";
import { t, titled } from "../i18n";
import { account } from "../state/accounts";
import { counted } from "../state/format";
import { open } from "../state/router";
import { toast } from "../state/toasts";
import { Button, Empty, Loading, Trouble } from "../ui/controls";
import { Hero } from "../ui/hero";
import { Page } from "../ui/page";
import { ItemRow, Shelf } from "../ui/rows";
import { raise } from "../ui/sheet";
import type { Opened } from "./album";

/** Somebody's public page on their service. */
export function User(props: Opened) {
  const [detail, setDetail] = createSignal<ProfileDetail | null>(null);
  void core.keptProfile(props.provider, props.id).then((kept) => !detail() && kept && setDetail(kept)).catch(() => {});
  const [read, { refetch }] = createResource(() => core.profile(props.provider, props.id, ({ value }) => setDetail(value)));
  createEffect(on(read, (found) => found && setDetail(found)));
  const [following, setFollowing] = createSignal(false);
  const follow = async () => {
    setFollowing(true);
    const followed = !detail()!.followed;
    setDetail({ ...detail()!, followed });
    await core.setProfileFollowed(props.provider, props.id, followed).catch(() => {
      setDetail({ ...detail()!, followed: !followed });
      toast(t("trouble-failed-detail"), { failed: true });
    });
    setFollowing(false);
  };
  const people = (circle: ProfileCircle, title: string) => raise((sheet) => {
    const [page, setPage] = createSignal<PeoplePage | null>(null);
    const [busy, setBusy] = createSignal(false);
    const more = async () => {
      setBusy(true);
      const next = await core.profilePeople(props.provider, props.id, circle, page()?.people.length ?? 0).catch(() => null);
      if (next) setPage((before) => ({ people: [...(before?.people ?? []), ...next.people], more: next.more && next.people.length > 0 }));
      setBusy(false);
    };
    void more();
    return (
      <>
        <h2 class="sheet-title">{title}</h2>
        <Show when={page() || !busy()} fallback={<Loading />}>
          <For each={page()?.people} fallback={<Empty text={t("trouble-not-loaded")} />}>
            {(item) => <div onClick={sheet.close}><ItemRow item={item} /></div>}
          </For>
          <Show when={page()?.more}><div class="middle"><Button label={t("releases-load-more")} busy={busy()} onClick={() => void more()} /></div></Show>
        </Show>
      </>
    );
  });
  const Count = (own: { circle: ProfileCircle; of: number | null }) => {
    const text = () => counted(`user-${own.circle.toLowerCase()}`, own.of!);
    return <Show when={own.of !== null}><button disabled={!detail()!.listed} onClick={() => people(own.circle, text())}>{text()}</button></Show>;
  };
  return (
    <Page title={detail()?.account.name ?? props.name ?? ""} hero={
      <Hero round cover={detail()?.account.cover ?? props.cover} icon="user-round" title={detail()?.account.name ?? props.name ?? ""} lines={
        <Show when={detail()}>
          <Show when={detail()!.handle}><p>{t("user-handle", { handle: detail()!.handle! })}</p></Show>
          <p class="names"><Count circle="Followers" of={detail()!.followers} /><Show when={detail()!.followers !== null && detail()!.following !== null}> · </Show><Count circle="Following" of={detail()!.following} /></p>
        </Show>
      } actions={
        <div class="actions">
          <Show when={detail() && !detail()!.own && detail()!.followed !== null && account()?.authenticated}>
            <Button label={t(detail()!.followed ? "user-followed" : "user-follow")} kind={detail()!.followed ? undefined : "primary"} disabled={following()} onClick={() => void follow()} />
          </Show>
          <Show when={detail()?.artistId}><Button label={t("user-artist")} onClick={() => open({ at: "artist", provider: props.provider, id: detail()!.artistId!, name: detail()!.account.name })} /></Show>
        </div>
      } />
    }>
      <Show when={detail()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={() => void refetch()} /></Show>}>
        <For each={detail()!.shelves} fallback={<Show when={!read.loading}><Empty icon="user-round" text={t(detail()!.own ? "user-empty-own" : "user-empty-detail")} /></Show>}>
          {(shelf) => <Shelf title={titled(shelf.title)} items={shelf.items} />}
        </For>
        <Show when={detail()!.about}><h2 class="section">{t("user-about")}</h2><p class="inset reading">{detail()!.about}</p></Show>
      </Show>
    </Page>
  );
}
