// The settings. Every subject has a page of its own, opened from the list this starts with.
import { createMemo, createResource, createSignal, For, Match, onCleanup, Show, Switch, type JSX } from "solid-js";
import { hear, phone } from "../bridge";
import { core, type EqualizerPreset, type LinkForm, type Preferences, type Scrobbler, type SonoraEntry, type StreamAsk, type StreamNetwork, type WritingSystem } from "../core";
import { language, languageName, LANGUAGES, number, speak, t } from "../i18n";
import { ServiceRows } from "../shell/signin";
import { account, accounts, shown, slug } from "../state/accounts";
import { megabytes } from "../state/format";
import { together } from "../state/player";
import { open, type SettingsPage } from "../state/router";
import { chooseFolder, folder, savable } from "../state/saves";
import { toast } from "../state/toasts";
import { CORNERS, corners, setCorners, adapt, adaptive, chooseTheme, themeId, THEMES, type Corners } from "../theme";
import { Button, Chips, IconButton, Loading } from "../ui/controls";
import { Cover } from "../ui/cover";
import { Icon, pack, PACKS, ServiceIcon, setPack } from "../ui/icon";
import { Page } from "../ui/page";
import { confirm, raise, SheetRow } from "../ui/sheet";

const SECTIONS: { title: string; pages: { page: SettingsPage; icon: string; label: string }[] }[] = [
  { title: "settings-page-providers", pages: [
    { page: "accounts", icon: "circle-user-round", label: "settings-accounts" },
    { page: "sonora", icon: "sonora", label: "settings-account" },
    { page: "scrobbling", icon: "audio-lines", label: "settings-page-scrobbling" },
    { page: "sessions", icon: "users-round", label: "settings-group-sessions" },
  ] },
  { title: "settings-page-playback", pages: [
    { page: "playback", icon: "play", label: "settings-page-playback" },
    { page: "quality", icon: "gauge", label: "settings-stream-quality" },
    { page: "sound", icon: "sliders-horizontal", label: "settings-equalizer" },
    { page: "lyrics", icon: "mic-vocal", label: "settings-page-lyrics" },
    { page: "storage", icon: "download", label: "settings-page-storage" },
  ] },
  { title: "settings-group-interface", pages: [
    { page: "appearance", icon: "palette", label: "settings-page-appearance" },
    { page: "language", icon: "message-circle", label: "settings-language" },
    { page: "about", icon: "info", label: "settings-page-about" },
  ] },
];

const Group = (props: { title?: string; children: JSX.Element }) => (
  <section class="group-of"><Show when={props.title}><h2 class="dim">{props.title}</h2></Show><div class="group">{props.children}</div></section>
);

/** A setting with its explanation and, at its end, what it is set to. */
const Setting = (props: { label: string; detail?: string; children?: JSX.Element }) => (
  <div class="setting"><span class="grow"><span class="block">{props.label}</span><Show when={props.detail}><span class="dim small">{props.detail}</span></Show></span>{props.children}</div>
);

/** A setting that is on or off. The whole row is the switch. */
const Toggle = (props: { label: string; detail?: string; on: boolean; onToggle: (on: boolean) => void; disabled?: boolean }) => (
  <button class="setting press-row" role="switch" aria-checked={props.on} disabled={props.disabled} onClick={() => props.onToggle(!props.on)}>
    <span class="grow"><span class="block">{props.label}</span><Show when={props.detail}><span class="dim small">{props.detail}</span></Show></span>
    <span class="switch"><i /></span>
  </button>
);

/** One of several choices, of which the chosen one carries a check. */
const Choice = (props: { label: string; detail?: string; chosen: boolean; onChoose: () => void; icon?: JSX.Element }) => (
  <button class="setting press-row" role="radio" aria-checked={props.chosen} onClick={props.onChoose}>
    {props.icon}
    <span class="grow"><span class="block">{props.label}</span><Show when={props.detail}><span class="dim small">{props.detail}</span></Show></span>
    <Show when={props.chosen}><Icon name="check" size={20} /></Show>
  </button>
);

const Leads = (props: { label: string; icon?: JSX.Element; detail?: string; onClick: () => void }) => (
  <button class="setting press-row" onClick={props.onClick}>
    {props.icon}
    <span class="grow"><span class="block">{props.label}</span><Show when={props.detail}><span class="dim small">{props.detail}</span></Show></span>
    <Icon name="chevron-right" size={18} class="dim" />
  </button>
);

const Field = (props: { value: string; hint: string; onInput: (value: string) => void; kind?: string }) => (
  <label class="field"><input type={props.kind ?? "text"} autocapitalize="off" autocorrect="off" value={props.value} placeholder={props.hint} aria-label={props.hint} onInput={(event) => props.onInput(event.currentTarget.value)} /></label>
);

/** Makes changes one after the other. A change that sends several settings together reads them in its
 *  turn, so it never takes back the one before it. */
function inTurn() {
  let line: Promise<unknown> = Promise.resolve();
  return (change: () => Promise<unknown>) =>
    (line = line.then(change).catch(() => toast(t("trouble-failed-detail"), { failed: true })));
}

/** The core's preferences, read again after each change so the page shows what was kept. They are about
 *  the account on show, and those of another are never drawn for it. */
function usePreferences() {
  const [read, { refetch }] = createResource(() => [shown(), account()?.away] as const, async ([of]) => ({ of, now: await core.preferences() }));
  const turn = inTurn();
  const then = (change: () => Promise<unknown>) => turn(change).then(() => refetch());
  const change = (made: Promise<unknown>) => { made.catch(() => {}); void then(() => made); };
  return { now: () => (read.latest?.of === slug() ? read.latest!.now : undefined), change, then };
}
type Kept = ReturnType<typeof usePreferences>;

export default function Settings(props: { page?: SettingsPage }) {
  const title = () => {
    if (!props.page) return t("nav-settings");
    if (props.page === "lyrics-sources") return t("settings-lyrics-sources");
    return t(SECTIONS.flatMap((section) => section.pages).find((one) => one.page === props.page)!.label);
  };
  const PAGES: Record<SettingsPage, () => JSX.Element> = {
    accounts: Accounts, appearance: Appearance, language: Language, playback: PlaybackPage, quality: Quality, sound: Sound,
    lyrics: LyricsPage, "lyrics-sources": LyricsSources, storage: Storage, scrobbling: Scrobbling, sonora: SonoraAccount, sessions: Sessions, about: About,
  };
  return <Page title={title()}><div class="settings">{props.page ? PAGES[props.page]() : <Index />}</div></Page>;
}

const Index = () => (
  <>
    <Show when={account()}>
      <button class="me press" onClick={() => open({ at: "setting", page: "accounts" })}>
        <Cover address={account()!.avatar} icon="user-round" round />
        <span class="grow"><span class="name clip block">{account()!.name}</span><span class="dim small">{account()!.service}</span></span>
        <Icon name="chevron-right" size={18} class="dim" />
      </button>
    </Show>
    <For each={SECTIONS}>
      {(section) => (
        <Group title={t(section.title)}>
          <For each={section.pages}>
            {(one) => <Leads icon={<Icon name={one.icon} size={21} class={one.icon === "sonora" ? "filled" : ""} />} label={t(one.label)} onClick={() => open({ at: "setting", page: one.page })} />}
          </For>
        </Group>
      )}
    </For>
  </>
);

function Accounts() {
  const [kept, { refetch }] = createResource(accounts, () => core.keptAccounts());
  const manage = (slug: string) => raise((sheet) => {
    // One that was signed out is gone before its sheet is.
    const before = kept.latest!.find((one) => one.slug === slug)!;
    const one = () => kept.latest?.find((one) => one.slug === slug) ?? before;
    const [libraries, { refetch: again }] = createResource(() => one().hasLibraries, () => core.serverLibraries(slug).catch(() => null));
    return (
      <>
        <h2 class="sheet-title">{one().service}</h2>
        <For each={one().identities}>
          {(identity) => <SheetRow label={identity.name} detail={identity.detail ?? undefined} end={<Show when={identity.active}><Icon name="check" size={20} /></Show>}
            onClick={() => { sheet.close(); void core.chooseIdentity(slug, identity.id).then(() => refetch()); }} />}
        </For>
        <Show when={libraries()?.all.length}>
          <h2 class="sheet-title">{t("settings-subsonic-library")}</h2>
          <For each={libraries()!.all}>
            {(library) => <SheetRow label={library.name ?? t("settings-subsonic-library-unnamed", { id: library.id })} disabled={library.missing}
              end={<Show when={library.chosen}><Icon name="check" size={20} /></Show>}
              onClick={() => {
                const chosen = libraries()!.all.filter((one) => one.chosen).map((one) => one.id);
                const ids = !libraries()!.several ? [library.id] : library.chosen ? chosen.filter((id) => id !== library.id) : [...chosen, library.id];
                void core.chooseLibraries(slug, ids).then(() => again());
              }} />}
          </For>
        </Show>
        <SheetRow danger icon={<Icon name="log-out" size={21} />} label={t("settings-sign-out")} onClick={() => { sheet.close(); void core.signOut(slug); }} />
      </>
    );
  });
  return (
    <>
      <Show when={kept.latest?.length}>
        <Group title={t("settings-provider-accounts")}>
          <For each={kept.latest}>
            {(one) => <Leads icon={<span class="service"><ServiceIcon kind={one.kind} size={24} /></span>} label={one.service}
              detail={one.guest ? t("login-guest-title") : one.label ?? one.connection?.server} onClick={() => manage(one.slug)} />}
          </For>
        </Group>
      </Show>
      <section class="group-of"><h2 class="dim">{t("mobile-add-service")}</h2><ServiceRows /></section>
    </>
  );
}

function Appearance() {
  const themes = [{ id: "system", name: t("settings-language-system"), colors: null }, { id: "dark", name: t("theme-dark"), colors: null }, { id: "light", name: t("theme-light"), colors: null }, ...THEMES];
  const swatch = (id: string, colors: Record<string, string> | null) => {
    const back = colors?.background ?? (id === "light" ? "#fafafa" : "#0b0b0b");
    const front = colors?.primary ?? (id === "light" ? "#171717" : "#fafafa");
    return <span class="swatch" style={{ background: id === "system" ? "linear-gradient(135deg, #fafafa 50%, #0b0b0b 50%)" : `linear-gradient(135deg, ${back} 62%, ${front} 62%)` }} />;
  };
  return (
    <>
      <Group title={t("settings-corners")}>
        <div class="setting"><Chips chosen={corners()} onChoose={setCorners} options={(Object.keys(CORNERS) as Corners[]).map((id) => ({ id, label: t(`corners-${id}`) }))} /></div>
      </Group>
      <Group title={t("settings-icons")}>
        <div class="setting"><Chips chosen={pack()} onChoose={setPack} options={PACKS.map((id) => ({ id, label: id[0].toUpperCase() + id.slice(1) }))} /></div>
      </Group>
      <Group><Toggle label={t("settings-adaptive")} detail={t("settings-adaptive-detail")} on={adaptive()} onToggle={adapt} /></Group>
      <Group title={t("settings-theme")}>
        <For each={themes}>{(theme) => <Choice icon={swatch(theme.id, theme.colors)} label={theme.name} chosen={themeId() === theme.id} onChoose={() => chooseTheme(theme.id)} />}</For>
      </Group>
    </>
  );
}

const Language = () => (
  <Group>
    <Choice label={t("settings-language-system")} chosen={language() === null} onChoose={() => void speak(null)} />
    <For each={LANGUAGES}>{(id) => <Choice label={languageName(id)} chosen={language() === id} onChoose={() => void speak(id)} />}</For>
  </Group>
);

const Loaded = (props: { kept: Kept; children: (now: () => Preferences) => JSX.Element }) =>
  <Show when={props.kept.now()} fallback={<Loading />}>{props.children(() => props.kept.now()!)}</Show>;

function PlaybackPage() {
  const kept = usePreferences();
  // What the service on show has no answer for is null, and is left out.
  return (
    <Loaded kept={kept}>
      {(now) => (
        <Group>
          <Show when={now().normalisation !== null}><Toggle label={t("settings-normalisation")} detail={t("settings-normalisation-detail")} on={now().normalisation!} onToggle={(on) => kept.change(core.setNormalisation(on))} /></Show>
          <Show when={now().gapless !== null}><Toggle label={t("settings-gapless")} detail={t("settings-gapless-detail")} on={now().gapless!} onToggle={(on) => kept.change(core.setGapless(on))} /></Show>
          <Show when={now().sponsorblock !== null}><Toggle label={t("settings-sponsorblock")} detail={t("settings-sponsorblock-detail")} on={now().sponsorblock!} onToggle={(on) => kept.change(core.setSponsorblock(on))} /></Show>
          <Show when={now().blockAi !== null}><Toggle label={t("settings-skip-ai-music")} detail={t("settings-skip-ai-music-detail")} on={now().blockAi!} onToggle={(on) => kept.change(core.setBlockAi(on))} /></Show>
        </Group>
      )}
    </Loaded>
  );
}

const BITRATES = [null, 320, 256, 192, 128, 96];
function Quality() {
  const kept = usePreferences();
  const level = (name: string) => t(`settings-stream-quality-${name === "HiRes" ? "hi-res" : name.toLowerCase()}`);
  return (
    <Loaded kept={kept}>
      {(now) => (
        <Show when={now().stream} fallback={<p class="inset dim">{t("common-not-available")}</p>}>
          <p class="inset dim">{t("settings-stream-quality-detail")}</p>
          <For each={[["Wifi", "mobile-quality-wifi"], ["Mobile", "mobile-quality-mobile"]] as [StreamNetwork, string][]}>
            {([network, title]) => {
              const ask = () => (network === "Wifi" ? now().stream!.wifi : now().stream!.mobile);
              const set = (part: Partial<StreamAsk>) => {
                const { kind } = now().stream!;
                void kept.then(async () => {
                  const { stream } = await core.preferences();
                  // The listener may have gone on to another service meanwhile.
                  if (stream?.kind === kind) await core.setStream(kind, network, { ...(network === "Wifi" ? stream.wifi : stream.mobile), ...part });
                });
              };
              return (
                <Group title={t(title)}>
                  <For each={now().stream!.offers}>
                    {(offer) => <Choice label={level(offer.level)} detail={offer.encoding} chosen={ask().level === offer.level} onChoose={() => set({ level: offer.level })} />}
                  </For>
                  <Show when={now().stream!.converts}>
                    <Setting label={t("settings-stream-format")}>
                      <Chips chosen={ask().format ?? "Original"} onChoose={(format) => set({ format: format === "Original" ? null : format })}
                        options={(["Original", "Mp3", "Opus", "Aac"] as const).map((id) => ({ id, label: t(`settings-stream-format-${id.toLowerCase()}`) }))} />
                    </Setting>
                    <Setting label={t("settings-stream-bitrate")}>
                      <Chips chosen={String(ask().bitrate)} onChoose={(rate) => set({ bitrate: rate === "null" ? null : Number(rate) })}
                        options={BITRATES.map((rate) => ({ id: String(rate), label: rate ? String(rate) : t("settings-stream-bitrate-unlimited") }))} />
                    </Setting>
                  </Show>
                </Group>
              );
            }}
          </For>
        </Show>
      )}
    </Loaded>
  );
}

const PRESETS: EqualizerPreset[] = ["Flat", "BassBoost", "BassReducer", "TrebleBoost", "Vocal", "Rock", "Pop", "Jazz", "Classical", "Electronic", "Acoustic", "Loudness"];
function Sound() {
  const kept = usePreferences();
  const [reach] = createResource(() => core.toneReach());
  /** What was set and is not read back yet, since bass and treble are sent together. */
  let tone: { bass?: number; treble?: number } = {};
  const tune = (part: typeof tone, settled: boolean) => {
    const mine = (tone = { ...tone, ...part });
    const { bass, treble } = { ...kept.now()!.equalizer!, ...mine };
    const made = core.setTone(bass, treble, settled);
    if (settled) void kept.then(() => made).then(() => { if (tone === mine) tone = {}; });
    else made.catch(() => {});
  };
  const dash = (name: string) => name.replace(/(?!^)([A-Z])/g, "-$1").toLowerCase();
  const decibels = (value: number) => `${value > 0 ? "+" : ""}${value.toFixed(1)} ${t("equalizer-decibels")}`;
  const Slider = (props: { label: string; value: number; onInput: (value: number, settled: boolean) => void }) => {
    const [held, setHeld] = createSignal<number | null>(null);
    return (
      <label class="slider"><span>{props.label}</span><output class="dim">{decibels(held() ?? props.value)}</output>
        <input type="range" min={-(reach() ?? 12)} max={reach() ?? 12} step="0.5" value={props.value} aria-label={props.label}
          onInput={(event) => { setHeld(event.currentTarget.valueAsNumber); props.onInput(held()!, false); }}
          onChange={(event) => { props.onInput(event.currentTarget.valueAsNumber, true); setHeld(null); }} />
      </label>
    );
  };
  /** The curve of what the equalizer does, as a path over a box 100 wide and 40 tall. */
  const curve = (response: number[]) => {
    const most = Math.max(6, ...response.map(Math.abs));
    return response.map((gain, at) => `${at ? "L" : "M"}${(at / Math.max(1, response.length - 1)) * 100} ${20 - (gain / most) * 17}`).join("");
  };
  return (
    <Loaded kept={kept}>
      {(now) => (
        <Show when={now().equalizer} fallback={<p class="inset dim">{t("common-not-available")}</p>}>
          <Group><Toggle label={t("settings-equalizer")} detail={t("settings-equalizer-detail")} on={now().equalizer!.on} onToggle={(on) => kept.change(core.setEqualizer(on))} /></Group>
          <div classList={{ faded: !now().equalizer!.on }} inert={!now().equalizer!.on}>
            <svg class="curve" viewBox="0 0 100 40" preserveAspectRatio="none" aria-hidden="true">
              <path class="zero" d="M0 20H100" /><path class="area" d={`${curve(now().equalizer!.response)}L100 40L0 40Z`} /><path class="line" d={curve(now().equalizer!.response)} />
            </svg>
            <Group title={t("equalizer-sound")}>
              <Slider label={t("equalizer-bass")} value={now().equalizer!.bass} onInput={(bass, settled) => tune({ bass }, settled)} />
              <Slider label={t("equalizer-treble")} value={now().equalizer!.treble} onInput={(treble, settled) => tune({ treble }, settled)} />
              <Toggle label={t("equalizer-limiter")} detail={t("equalizer-limiter-detail")} on={now().equalizer!.limiter} onToggle={(on) => kept.change(core.setLimiter(on))} />
            </Group>
            <Group>
              <Show when={now().equalizer!.drawn}><Choice label={t("settings-equalizer-custom")} chosen={now().equalizer!.preset === null} onChoose={() => kept.change(core.playDrawnCurve())} /></Show>
              <For each={PRESETS}>{(preset) => <Choice label={t(`settings-equalizer-${dash(preset)}`)} chosen={now().equalizer!.preset === preset} onChoose={() => kept.change(core.playPreset(preset))} />}</For>
            </Group>
          </div>
        </Show>
      )}
    </Loaded>
  );
}

const SYSTEMS: Record<WritingSystem, string> = {
  Japanese: "language-ja", Chinese: "language-zh", Korean: "language-ko", Arabic: "language-ar",
  Cyrillic: "settings-romanization-cyrillic", Greek: "settings-romanization-greek", Other: "settings-romanization-other",
};
function LyricsPage() {
  const kept = usePreferences();
  return (
    <Loaded kept={kept}>
      {(now) => {
        const lyrics = () => now().lyrics;
        return (
          <>
            <Group>
              <Toggle label={t("settings-lyrics")} detail={t("settings-lyrics-detail")} on={lyrics().on} onToggle={(on) => kept.change(core.setLyrics(on))} />
              <Setting label={t("settings-fullscreen-lyrics-size")} detail={`${lyrics().scale}%`}>
                <IconButton icon="minus" label={`${t("settings-fullscreen-lyrics-size")} −`} disabled={!lyrics().smaller} onClick={() => kept.change(core.stepLyricsScale(false))} />
                <IconButton icon="plus" label={`${t("settings-fullscreen-lyrics-size")} +`} disabled={!lyrics().larger} onClick={() => kept.change(core.stepLyricsScale(true))} />
              </Setting>
              <Toggle label={t("settings-karaoke-lyrics")} detail={t("settings-karaoke-lyrics-detail")} on={lyrics().karaoke} onToggle={(on) => kept.change(core.setKaraoke(on))} />
              <Toggle label={t("settings-blur-lyrics")} detail={t("settings-blur-lyrics-detail")} on={lyrics().blur} onToggle={(on) => kept.change(core.setBlurLyrics(on))} />
              <Leads label={t("settings-lyrics-sources")} detail={lyrics().sources.filter((source) => source.on).map((source) => source.title).join(", ")} onClick={() => open({ at: "setting", page: "lyrics-sources" })} />
            </Group>
            <Group title={t("settings-romanized-lyrics")}>
              <Toggle label={t("settings-romanized-lyrics")} on={lyrics().romanized} onToggle={(on) => kept.change(core.setRomanizedLyrics(on))} />
              <Show when={lyrics().romanized}>
                <Toggle label={t("settings-romanized-first")} detail={t("settings-romanized-first-detail")} on={lyrics().romanizedFirst} onToggle={(on) => kept.change(core.setRomanizedFirst(on))} />
                <For each={lyrics().systems}>{(one) => <Toggle label={t(SYSTEMS[one.system])} on={one.on} onToggle={(on) => kept.change(core.setRomanizedSystem(one.system, on))} />}</For>
              </Show>
            </Group>
          </>
        );
      }}
    </Loaded>
  );
}

function LyricsSources() {
  const kept = usePreferences();
  return (
    <Loaded kept={kept}>
      {(now) => (
        <>
          <p class="inset dim">{t("settings-lyrics-priority-detail")}</p>
          <Group>
            <For each={now().lyrics.sources}>
              {(source, index) => (
                <div class="ordered">
                  <IconButton icon="chevron-up" label={`${source.title} ↑`} disabled={index() === 0} onClick={() => kept.change(core.moveLyricsSource(source.name, index() - 1))} />
                  <Toggle label={source.title} on={source.on} onToggle={(on) => kept.change(core.setLyricsSource(source.name, on))} />
                </div>
              )}
            </For>
          </Group>
          <Group><Toggle label={t("settings-lyrics-preference-word-synced")} detail={t("settings-lyrics-preference-detail")} on={now().lyrics.wordedFirst} onToggle={(on) => kept.change(core.setWordedLyricsFirst(on))} /></Group>
        </>
      )}
    </Loaded>
  );
}

const SIZES = [1, 2, 5, 10, 20];
function Storage() {
  const [kept, { refetch }] = createResource(() => core.downloadSettings());
  const [usage, { refetch: measure }] = createResource(() => core.downloadUsage());
  const turn = inTurn();
  const set = (part: object) => void turn(async () => core.setDownloadSettings({ ...(await core.downloadSettings()), ...part })).then(() => refetch());
  return (
    <Show when={kept.latest} fallback={<Loading />}>
      <Group title={t("settings-group-downloads")}>
        <Toggle label={t("mobile-downloads-wifi")} on={kept.latest!.wifiOnly} onToggle={(wifiOnly) => set({ wifiOnly })} />
        <Setting label={t("settings-space-used")} detail={usage.latest ? megabytes(usage.latest.downloads) : t("settings-size-measuring")}>
          <Button label={t("settings-downloads-remove")} disabled={!usage.latest?.downloads} onClick={() =>
            confirm(t("settings-downloads-remove"), t("mobile-downloads-remove-detail"), t("settings-downloads-remove"), () => void core.removeAllDownloads().then(() => measure()))} />
        </Setting>
      </Group>
      <Show when={accounts().some((one) => savable(one.slug))}>
        <Group title={t("mobile-save")}>
          <Leads icon={<Icon name="folder" size={20} />} label={t("mobile-save-folder")} detail={folder()?.name ?? t("mobile-save-no-folder")} onClick={() => void chooseFolder()} />
        </Group>
      </Show>
      <Group title={t("settings-group-cache")}>
        <Toggle label={t("settings-keep-tracks")} on={kept.latest!.keepsPlayed} onToggle={(keepsPlayed) => set({ keepsPlayed })} />
        <Show when={kept.latest!.keepsPlayed}>
          <Setting label={t("settings-cache-size")}>
            <Chips chosen={String(kept.latest!.cacheGigabytes)} onChoose={(size) => set({ cacheGigabytes: Number(size) })}
              options={[...new Set([...SIZES, kept.latest!.cacheGigabytes])].sort((a, b) => a - b).map((size) => ({ id: String(size), label: t("unit-gb", { value: number(size) }) }))} />
          </Setting>
        </Show>
        <Setting label={t("settings-space-used")} detail={usage.latest ? megabytes(usage.latest.played) : t("settings-size-measuring")}>
          <Button label={t("settings-cache-clear")} disabled={!usage.latest?.played} onClick={() => void core.clearPlayed().then(() => measure())} />
        </Setting>
      </Group>
    </Show>
  );
}

/** What each way to link a scrobbler asks for. */
const FORMS: Record<LinkForm, string[]> = {
  Approval: [], Keys: ["common-api-key", "settings-scrobble-secret"], Token: ["settings-scrobble-token", "settings-scrobble-server-optional"],
  Server: ["common-server-address", "common-api-key"], Password: ["settings-scrobble-handle", "settings-scrobble-app-password"],
};
function Scrobbling() {
  const [list, { refetch }] = createResource(() => core.scrobblers());
  const [from, { refetch: again }] = createResource(accounts, (accounts) => Promise.all(accounts.map(async (one) => ({ one, on: await core.scrobbles(one.slug) }))));
  const link = (scrobbler: Scrobbler) => raise((sheet) => {
    const [form, setForm] = createSignal(scrobbler.form);
    const [first, setFirst] = createSignal("");
    const [second, setSecond] = createSignal("");
    const [busy, setBusy] = createSignal(false);
    const [problem, setProblem] = createSignal<string | null>(null);
    const go = async () => {
      setBusy(true);
      setProblem(null);
      const outcome = await core.linkScrobbler(scrobbler.id, form(), first().trim(), second().trim(), ({ value }) => void phone.openUrl(value)).catch(() => "Failed");
      setBusy(false);
      void refetch();
      if (outcome === "Linked" || outcome === "Cancelled") { void phone.returnHere(); return sheet.close(); }
      setProblem(t(outcome === "KeyRefused" ? "settings-scrobble-key-refused" : outcome === "Offline" ? "trouble-offline" : "settings-scrobble-failed"));
    };
    return (
      <div class="sheet-form">
        <h2>{t("settings-scrobble-title", { service: scrobbler.name })}</h2>
        <Show when={problem()}><p class="problem" role="alert">{problem()}</p></Show>
        <For each={FORMS[form()]}>
          {(hint, index) => <Field hint={t(hint)} kind={index() === 1 && form() !== "Token" ? "password" : "text"} value={index() ? second() : first()} onInput={index() ? setSecond : setFirst} />}
        </For>
        <Button kind="primary" label={t("settings-scrobble-connect")} busy={busy()} disabled={FORMS[form()].length > 0 && !first().trim()} onClick={() => void go()} />
        <Show when={scrobbler.signup && form() !== "Approval"}><Button label={t(form() === "Token" ? "settings-scrobble-token-request" : form() === "Password" ? "settings-scrobble-password-request" : "settings-scrobble-request")} onClick={() => void phone.openUrl(scrobbler.signup!)} /></Show>
        <Show when={scrobbler.alternative && form() !== scrobbler.alternative}><Button label={t("settings-scrobble-own-key")} onClick={() => setForm(scrobbler.alternative!)} /></Show>
      </div>
    );
  });
  const manage = (scrobbler: Scrobbler) => raise((sheet) => (
    <>
      <h2 class="sheet-title">{scrobbler.name}</h2>
      <SheetRow danger icon={<Icon name="log-out" size={21} />} label={t("settings-scrobble-disconnect")} onClick={() => { sheet.close(); void core.unlinkScrobbler(scrobbler.id).then(() => refetch()); }} />
    </>
  ));
  return (
    <Show when={list.latest} fallback={<Loading />}>
      <Group>
        <For each={list.latest}>
          {(one) => (
            <Show when={one.linked} fallback={<Leads icon={<span class="service"><ServiceIcon kind={one.id} size={24} /></span>} label={one.name} onClick={() => link(one)} />}>
              <div class="ordered">
                <Toggle label={one.name} detail={one.refused ? t("settings-scrobble-key-refused") : one.account ? t("settings-scrobble-as", { name: one.account }) : t("settings-scrobble-on")} on={one.on} onToggle={(on) => void core.setScrobbler(one.id, on).then(() => refetch())} />
                <IconButton icon="ellipsis" label={t("common-more")} onClick={() => manage(one)} />
              </div>
            </Show>
          )}
        </For>
      </Group>
      <Show when={list.latest!.some((one) => one.linked) && from.latest?.length}>
        <Group>
          <For each={from.latest}>{({ one, on }) => <Toggle label={t("settings-scrobble-provider", { provider: one.service })} on={on} onToggle={(on) => void core.setScrobbles(one.slug, on).then(() => again())} />}</For>
        </Group>
      </Show>
    </Show>
  );
}

const ENTRY: Partial<Record<SonoraEntry, string>> = {
  BadEmail: "mobile-sonora-email-wrong", BadServer: "settings-account-bad-server", Closed: "mobile-sonora-closed",
  WrongCode: "mobile-sonora-code-wrong", Busy: "settings-account-busy", Unreachable: "settings-account-unreachable",
};
function SonoraAccount() {
  const [read, { refetch }] = createResource(() => core.sonoraAccount());
  onCleanup(hear((event) => event.kind === "sonoraAccount" && void refetch()));
  const [email, setEmail] = createSignal("");
  const [code, setCode] = createSignal("");
  const [sent, setSent] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal<string | null>(null);
  const go = async () => {
    setBusy(true);
    setProblem(null);
    // An empty address is the official server.
    const answer = await (sent() ? core.enterSonoraAccount("", email().trim(), code().trim(), "Android") : core.askSonoraCode("", email().trim())).catch(() => "Unreachable" as const);
    setBusy(false);
    if (answer !== "Done") return void setProblem(t(ENTRY[answer]!));
    if (sent()) void refetch();
    else setSent(true);
  };
  return (
    <Show when={read.state !== "pending"} fallback={<Loading />}>
      <Show when={read.latest} fallback={
        <div class="sheet-form">
          <span class="service large"><Icon name="sonora" size={34} class="filled" /></span>
          <h2>{t("settings-account-pitch")}</h2>
          <p class="dim">{sent() ? t("mobile-sonora-code-sent", { email: email().trim() }) : t("onboarding-account-detail")}</p>
          <Show when={problem()}><p class="problem" role="alert">{problem()}</p></Show>
          <Show when={sent()} fallback={<Field kind="email" hint={t("mobile-sonora-email")} value={email()} onInput={setEmail} />}>
            <Field hint={t("mobile-sonora-code")} value={code()} onInput={setCode} />
          </Show>
          <Button kind="primary" label={t("settings-account-continue")} busy={busy()} disabled={!(sent() ? code() : email()).trim()} onClick={() => void go()} />
        </div>
      }>
        <Group><Setting label={read.latest!.name} detail={`${read.latest!.email} · ${t(read.latest!.sync === "Syncing" ? "settings-account-syncing" : read.latest!.sync === "Synced" ? "settings-account-synced" : "settings-account-waiting")}`} /></Group>
        <Group>
          <Toggle label={t("settings-group-sonora-remote")} detail={t("onboarding-account-devices")} on={read.latest!.remote} onToggle={(on) => void core.setSonoraRemote(on).then(() => refetch())} />
          <Leads label={t("settings-account-profile")} onClick={() => void phone.openUrl(read.latest!.page)} />
        </Group>
        <div class="inset"><Button label={t("settings-account-leave")} onClick={() => void core.leaveSonoraAccount().then(() => { setSent(false); void refetch(); })} /></div>
      </Show>
    </Show>
  );
}

function Sessions() {
  const [code, setCode] = createSignal("");
  const here = createMemo(() => { const now = together(); return typeof now === "object" ? now.Here.session : null; });
  return (
    <Switch>
      <Match when={together() === "Joining"}><Loading /></Match>
      <Match when={here()}>
        <div class="sheet-form">
          <p class="dim">{here()!.reconnecting ? t("devices-session-reconnecting") : t(here()!.anyService ? "devices-session-code-detail-any" : "devices-session-code-detail", { provider: here()!.service })}</p>
          <p class="code">{here()!.code}</p>
          <Button kind="primary" icon="upload" label={t("mobile-share")} onClick={() => void phone.share(here()!.code)} />
        </div>
        <Group title={t("devices-session-people", { count: here()!.members.length })}>
          <For each={here()!.members}>
            {(member) => (
              <div class="setting">
                <div class="thumb"><Cover address={member.image} icon="user-round" round /></div>
                <span class="grow"><span class="block clip">{member.name}</span><span class="dim small">{[member.host ? t("devices-jam-host") : "", member.you ? t("devices-jam-you") : "", member.service ?? ""].filter(Boolean).join(" · ")}</span></span>
                <Show when={here()!.hosting && !member.you}><IconButton icon="user-round-minus" label={t("devices-jam-remove-member", { name: member.name })} onClick={() => void core.removeFromSession(member.id)} /></Show>
              </div>
            )}
          </For>
        </Group>
        <div class="inset"><Button kind="danger" label={t(here()!.hosting ? "devices-session-end" : "devices-session-leave")} onClick={() => void core.leaveSession()} /></div>
      </Match>
      <Match when={true}>
        <div class="sheet-form">
          <span class="service large"><Icon name="users-round" size={32} /></span>
          <h2>{t("onboarding-sessions-title")}</h2><p class="dim">{t("onboarding-sessions-detail")}</p>
          <Button kind="primary" label={t("devices-session-start")} onClick={() => void core.startSession()} />
          <Field hint={t("mobile-session-code-hint")} value={code()} onInput={setCode} />
          <Button label={t("devices-session-join-confirm")} disabled={!code().trim()} onClick={() => void core.joinSession(code().trim())} />
        </div>
      </Match>
    </Switch>
  );
}

const About = () => (
  <>
    <div class="sheet-form"><Icon name="sonora" size={64} class="filled" /><h2>{t("settings-version-title", { version: __VERSION__ })}</h2><p class="dim">{t("mobile-version-core")}</p></div>
    <Group>
      <Leads label={t("settings-source")} detail={t("settings-source-detail")} onClick={() => void phone.openUrl("https://github.com/sonorahq/sonora")} />
      <Leads label={t("settings-license")} detail={t("settings-license-detail")} onClick={() => void phone.openUrl("https://www.gnu.org/licenses/gpl-3.0.html")} />
    </Group>
    <p class="sum dim">{t("settings-notice")}</p>
  </>
);
