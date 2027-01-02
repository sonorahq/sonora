// Songs saved as files in a folder of the phone, apart from the downloads that play inside Sonora.
import { createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { hear, phone, type Folder, type SaveKind, type Saves, type SaveStanding } from "../bridge";
import { t } from "../i18n";
import { accounts } from "./accounts";
import { remembered } from "./remembered";
import { toast } from "./toasts";

const YOUTUBE = "youtube";
/** The services whose songs are saved, as `saves.rs` lists them. */
const SERVICES = [YOUTUBE, "plex", "jellyfin"];

const kindOf = (provider: string) => accounts().find((one) => one.slug === provider)?.kind ?? "";
export const savable = (provider: string) => SERVICES.includes(kindOf(provider));

/** Whether the listener has read what YouTube Music songs may be saved for. */
export const [noticed, setNoticed] = remembered("savingNotice", false);
export const needsNotice = (kind: string) => kind === YOUTUBE && !noticed();
export const needsNoticeFor = (provider: string) => needsNotice(kindOf(provider));

/** How far saving is, or nothing while nothing is saved. */
export const [saves, setSaves] = createSignal<Saves | null>(null);
const through = (saves: Saves) => saves.saved + saves.kept + saves.failed;

/** One thing that is or was saved since the launch, by a key of its own. */
export type SaveJobNow = SaveStanding & { key: string };
const [kept, setKept] = createStore<{ jobs: SaveJobNow[] }>({ jobs: [] });
export const saveJobs = () => kept.jobs;
export const isThrough = (job: SaveStanding) => job.through >= job.total;
const keyOf = (one: { provider: string; kind: SaveKind; id: string }) => `${one.provider} ${one.kind} ${one.id}`;
/** The job that saves or saved a thing, or nothing when none did. */
export const saveOf = (provider: string, kind: SaveKind, id: string) =>
  kept.jobs.find((job) => job.key === keyOf({ provider, kind, id }));

/** Takes in the jobs under way and keeps those that are through, each thing once. */
function keepJobs(jobs: SaveStanding[]) {
  const now = new Map(jobs.map((job) => [keyOf(job), { ...job, key: keyOf(job) }]));
  const before = kept.jobs.filter((job) => isThrough(job) && !now.has(job.key));
  setKept("jobs", reconcile([...now.values(), ...before.map((job) => ({ ...job }))], { key: "key" }));
}

export const [folder, setFolder] = createSignal<Folder | null>(null);
/** Lets the listener choose the folder, and answers whether there is one now. */
export async function chooseFolder(): Promise<boolean> {
  try {
    const chosen = await phone.pickFolder();
    if (chosen) setFolder(chosen);
    return chosen !== null;
  } catch {
    return false;
  }
}
export const readFolder = () => phone.folder().then(setFolder).catch(() => setFolder(null));

export function followSaves() {
  hear((event) => {
    if (event.kind !== "saves") return;
    const now = event.value;
    keepJobs(now.jobs);
    if (!now.total) return setSaves(null);
    if (now.name !== null || through(now) < now.total) return setSaves(now);
    setSaves(null);
    if (now.failed) return toast(t("mobile-save-failed", { count: now.failed }), { failed: true });
    toast(now.saved ? t("mobile-save-done", { count: now.saved }) : t("mobile-save-nothing-new"));
  });
  void phone.saves().then((now) => { if (now?.total) { setSaves(now); keepJobs(now.jobs); } }).catch(() => {});
  void readFolder();
}
