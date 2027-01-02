#!/usr/bin/env python3
"""Checks out sonora-core for the mobile app and writes the bridge to it.

The app links the `mobile` crate of sonora-core, the object its phone apps reach through UniFFI. That
crate builds only as a C library and its types do not serialize, so this script

1. checks out the revision the root Cargo.toml pins into vendor/sonora-core-mobile,
2. lets the crate link as Rust and derives serde for every type UniFFI exports,
3. hands out what starts an engine of an account, which `saves.rs` fetches files with,
4. writes one Tauri command per exported method and the TypeScript that calls it.

usage: mobile/scripts/core.py [--check]

Run it after cloning and whenever the revision moves. `--check` fails when the written bridge is not
what the checkout asks for.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "vendor" / "sonora-core-mobile"
CRATE = CORE / "crates" / "mobile"
COMMANDS = ROOT / "mobile" / "src-tauri" / "src" / "commands.rs"
BINDINGS = ROOT / "mobile" / "src" / "core.ts"
REMOTE = "https://github.com/sonorahq/sonora-core"

# What the app wires by hand in src-tauri, or has no use for.
SKIPPED = {
    "start", "picture", "song_comments", "spectrum_feed", "export_log",
    "watch_accounts", "watch_downloads", "watch_library", "watch_sonora_account",
    "attach_web_player", "web_player_said", "web_player_lost",
    "attach_system_player", "system_player_stands", "system_player_said", "system_player_failed",
    "mint_asked", "mint_wanted", "mint_script", "mint_answer", "mint_closed",
    "check_asked", "check_wanted", "check_answer", "check_over",
    "set_network", "follow_devices", "leave_devices", "tell_volume", "set_away_volume",
}
# Types no command names but the events carry.
EVENTS = {"Playback", "Queue", "Problem", "PlayerNotice", "Together", "SessionNotice"}
NUMBERS = {"u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64", "usize"}
DERIVE = re.compile(r"#\[derive\(([^\]]*?uniffi::(Record|Enum|Error)[^\]]*?)\)\]", re.S)


def git(*args):
    subprocess.run(["git", "-C", str(CORE), *args], check=True)


def pinned():
    manifest = (ROOT / "Cargo.toml").read_text()
    return re.search(r'sonora-core", rev = "([0-9a-f]{40})"', manifest).group(1)


def checkout(rev):
    if not (CORE / ".git").exists():
        CORE.mkdir(parents=True, exist_ok=True)
        git("init", "-q")
        git("remote", "add", "origin", REMOTE)
    git("fetch", "-q", "--depth", "1", "origin", rev)
    git("checkout", "-q", "--force", rev)


def sources():
    return [p for p in sorted((CRATE / "src").rglob("*.rs")) if "tests" not in p.parts and p.stem != "tests"]


def patch():
    """Everything the app needs of the crate that UniFFI does not. Sign-ins and settings kept on disk
    read the same, since only types that never serialized get names of their own."""
    manifest = CRATE / "Cargo.toml"
    manifest.write_text(manifest.read_text().replace(
        'crate-type = ["staticlib", "cdylib"]', 'crate-type = ["rlib"]'))

    for path in sources():
        text = path.read_text()

        def derive(found):
            names, kind = found.group(1), found.group(2)
            if "Serialize" in names:
                return found.group(0)
            case = "rename_all" if kind == "Record" else "rename_all_fields"
            names = names.rstrip().rstrip(",")
            return (f"#[derive({names}, serde::Serialize, serde::Deserialize)]\n"
                    f'#[serde({case} = "camelCase")]')

        text = DERIVE.sub(derive, text)
        # Whether an account is away is never written down, but the page has to hear of it.
        text = text.replace("#[serde(skip)]\n    pub", "#[serde(default, skip_deserializing)]\n    pub")
        text = re.sub(r"^(?:pub(?:\(crate\))? )?mod (?!tests\b)(\w+);", r"pub mod \1;", text, flags=re.M)
        path.write_text(text)


    # `saves.rs` fetches files with an engine of its own, apart from the core's downloads.
    lib = CRATE / "src" / "lib.rs"
    lib.write_text(lib.read_text() + ENGINES)
    # A list of songs shows how far each of them is, which the core tells one song at a time.
    downloads = CRATE / "src" / "downloads.rs"
    downloads.write_text(downloads.read_text() + SHARES)
    # `suggestions.rs` deals out what smart shuffle would mix into a playlist.
    playlists = CRATE / "src" / "playlists.rs"
    playlists.write_text(playlists.read_text() + SUGGESTIONS)


ENGINES = """
impl Sonora {
    /// What starts an engine for the account `provider`.
    pub fn engines(&self, provider: &str) -> anyhow::Result<Arc<dyn music::PlaybackFactory>> {
        self.accounts.playback(provider)
    }
}
"""


SHARES = """
impl Sonora {
    /// Where each of `ids` stands and how much of it has arrived, from 0 to 1.
    pub fn track_downloads(&self, provider: &str, ids: &[String]) -> Vec<Option<(DownloadState, f32)>> {
        let state = self.downloads.state();
        let line = state.lines.get(provider);
        ids.iter()
            .map(|id| Some((line?.state(id)?, line?.share(std::iter::once(id.as_str())))))
            .collect()
    }
}
"""


SUGGESTIONS = """
/// Songs a service recommends, with where the next ones come from.
pub type Suggested = (Vec<music::Track>, Option<logic::smart::Source>);

impl Sonora {
    /// Draws songs that go with the playlist `id` from `source`, as smart shuffle does. Nothing when
    /// the service recommends none.
    pub async fn draw_suggestions(
        &self,
        provider: String,
        id: String,
        source: logic::smart::Source,
    ) -> Result<Option<Suggested>, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let features = &signed.features;
            if !logic::smart::offered(features) {
                return Ok(None);
            }
            let mixed = logic::smart::Mixed::Playlist(id);
            let (mut tracks, next) = logic::smart::draw(&*signed.api, features, &mixed, source).await?;
            if accounts.settings.blocks_ai() {
                logic::ai::drop_marked(features.get::<dyn music::features::AiMarks>(), &mut tracks).await;
            }
            Ok(Some((tracks, next)))
        })
        .await
    }

    /// The songs behind `ids`, without those nobody has read yet.
    pub fn known_songs(&self, provider: &str, ids: &[String]) -> Vec<music::Track> {
        self.accounts.pooled(provider, ids)
    }

    /// `tracks` as the page takes them, which it can name by their ids from then on.
    pub fn copies(&self, provider: &str, tracks: &[music::Track]) -> Vec<crate::Track> {
        self.accounts.copier(provider).tracks(tracks)
    }
}
"""


def module(path):
    parts = list(path.relative_to(CRATE / "src").with_suffix("").parts)
    return "::".join(["sonora_core", *([] if parts == ["lib"] else parts)])


def bare(text):
    return re.sub(r"^\s*(//.*|#\[.*\])$", "", text, flags=re.M)


def split(text):
    """Splits at the commas that stand outside every bracket."""
    parts, depth, last = [], 0, ""
    for char in text:
        depth += (char in "<({") - (char in ">)}")
        if char == "," and depth == 0:
            parts.append(last)
            last = ""
        else:
            last += char
    return [p.strip() for p in [*parts, last] if p.strip()]


def closed(text, start):
    """The text inside the brackets that open at `start`."""
    pairs = {"{": "}", "(": ")"}
    opening, closing, depth = text[start], pairs[text[start]], 0
    for at in range(start, len(text)):
        depth += (text[at] == opening) - (text[at] == closing)
        if depth == 0:
            return text[start + 1:at]
    raise ValueError("unclosed")


# Names of Rust arguments that TypeScript keeps for itself.
TAKEN = {"public": "isPublic"}


def camel(name):
    head, *tail = name.split("_")
    return head + "".join(part.capitalize() for part in tail)


class Reader:
    def __init__(self):
        self.types, self.traits, self.methods, self.aliases = {}, {}, [], {}
        for path in sources():
            self.read(path)

    def read(self, path):
        text = path.read_text()
        self.aliases.update((b, a) for a, b in re.findall(r"\b([A-Z]\w+) as ([A-Z]\w+)", text))
        for found in DERIVE.finditer(text):
            head = re.compile(r"pub (struct|enum) (\w+)[^{;]*\{").search(text, found.end())
            body = bare(closed(text, head.end() - 1))
            self.types[head.group(2)] = (module(path), head.group(1), body)
        for found in re.finditer(r"#\[uniffi::export\(with_foreign\)\]\npub trait (\w+)[^{]*\{", text):
            self.traits[found.group(1)] = (module(path), self.signatures(closed(text, found.end() - 1)))
        for found in re.finditer(r"#\[uniffi::export\]\nimpl Sonora \{", text):
            self.methods += self.signatures(closed(text, found.end() - 1))

    @staticmethod
    def signatures(body):
        out = []
        docs = ""
        for found in re.finditer(r"^((?:    ///.*\n)*)(?:    #\[.*\]\n)*    (?:pub )?(async )?fn (\w+)\(", body, re.M):
            inside = closed(body, found.end() - 1)
            rest = body[found.end() + len(inside) + 1:]
            answer = re.match(r"\s*->\s*(.+?)\s*[{;]", rest, re.S)
            args = [tuple(x.strip() for x in a.split(":", 1)) for a in split(inside) if "self" not in a.split(":")[0]]
            docs = [line.strip()[3:].strip() for line in found.group(1).splitlines()]
            out.append((found.group(3), bool(found.group(2)), args, answer.group(1) if answer else "()", docs))
        return out

    def rust(self, name):
        """A type as the bridge has to spell it."""
        def full(found):
            word = found.group(0).split("::")[-1]
            return f"{self.types[word][0]}::{word}" if word in self.types else found.group(0)
        return re.sub(r"[\w:]+", full, name)

    def script(self, name):
        name = name.strip()
        generic = re.fullmatch(r"(\w+)<(.*)>", name, re.S)
        if generic:
            inner = split(generic.group(2))
            match generic.group(1):
                case "Option":
                    return f"{self.script(inner[0])} | null"
                case "Vec":
                    of = self.script(inner[0])
                    return f"({of})[]" if "|" in of else f"{of}[]"
                case "Result":
                    return self.script(inner[0])
        name = name.split("::")[-1]
        if name not in self.types:
            name = self.aliases.get(name, name)
        if name in NUMBERS:
            return "number"
        return {"String": "string", "bool": "boolean", "()": "void"}.get(name, name)

    def fields(self, body):
        out = []
        for field in split(body):
            name, kind = re.match(r"(?:pub )?(\w+):\s*(.+)", field, re.S).groups()
            out.append(f"{camel(name)}: {self.script(kind)}")
        return "; ".join(out)

    def declaration(self, name):
        _, kind, body = self.types[name]
        if kind == "struct":
            inside = "".join(f"  {field};\n" for field in self.fields(body).split("; ") if field)
            return f"export interface {name} {{\n{inside}}}\n"
        variants = []
        for variant in split(body):
            plain = re.fullmatch(r"(\w+)", variant)
            shaped = re.match(r"(\w+)\s*\{(.*)\}", variant, re.S)
            variants.append(f'"{plain.group(1)}"' if plain else
                            f"{{ {shaped.group(1)}: {{ {self.fields(shaped.group(2))} }} }}")
        return f"export type {name} =\n" + "".join(f"  | {v}\n" for v in variants).rstrip("\n") + ";\n"

    def reached(self, names):
        """Every type the named ones are made of, themselves included."""
        seen, queue = set(), list(names)
        while queue:
            name = queue.pop()
            if name in self.types and name not in seen:
                seen.add(name)
                queue += re.findall(r"\w+", self.types[name][2])
        return sorted(seen)


def write(core):
    methods = sorted((m for m in core.methods if m[0] not in SKIPPED), key=lambda m: m[0])
    sinks, used, commands, calls = {}, set(EVENTS) | {"CoreError", "PlaylistError"}, [], []
    for name, waits, args, answer, docs in methods:
        taken, given, script = [], [], []
        for arg, kind in args:
            foreign = re.fullmatch(r"Arc<dyn (\w+)>", kind)
            if foreign:
                trait = foreign.group(1)
                sinks[trait] = core.traits[trait]
                taken.append(f"{arg}: Channel<Value>")
                given.append(f"Arc::new({trait}({arg}))")
                script.append((camel(arg), f"(told: {trait}) => void", True))
            else:
                used |= set(re.findall(r"\w+", kind))
                taken.append(f"{arg}: {core.rust(kind)}")
                given.append(arg)
                script.append((camel(arg), core.script(kind), False))
        used |= set(re.findall(r"\w+", answer))
        attribute = "#[tauri::command]" if waits else "#[tauri::command(async)]"
        heading = f"pub {'async ' if waits else ''}fn {name}"
        params = ", ".join(["core: State<'_, Core>", *taken])
        returns = "" if answer == "()" else f" -> {core.rust(answer)}"
        commands.append(f"{attribute}\n{heading}({params}){returns} {{\n"
                        f"    core.0.{name}({', '.join(given)}){'.await' if waits else ''}\n}}\n")
        if docs:
            calls.append("  /** " + " ".join(docs).replace("*/", "") + " */")
        passed = ", ".join(f"{n}: channel({n})" if sink else f"{n}: {TAKEN[n]}" if n in TAKEN else n
                           for n, _, sink in script)
        calls.append(f"  {camel(name)}: ({', '.join(f'{TAKEN.get(n, n)}: {k}' for n, k, _ in script)}) =>\n"
                     f"    invoke<{core.script(answer)}>(\"{name}\"{f', {{ {passed} }}' if passed else ''}),")

    rust = ["// Written by mobile/scripts/core.py. Run it again instead of editing this file.",
            "#![allow(clippy::too_many_arguments)]\n",
            "use std::sync::Arc;\n",
            "use serde_json::{Value, json};",
            "use tauri::State;",
            "use tauri::ipc::Channel;\n",
            "use crate::Core;\n"]
    script = ["// Written by mobile/scripts/core.py. Run it again instead of editing this file.\n",
              'import { channel, invoke } from "./bridge";\n']
    for trait, (where, signatures) in sorted(sinks.items()):
        rust.append(f"struct {trait}(Channel<Value>);\n\nimpl {where}::{trait} for {trait} {{")
        shapes = []
        for name, _, args, _, _ in signatures:
            taken = ", ".join(["&self", *(f"{a}: {core.rust(k)}" for a, k in args)])
            value = args[0][0] if len(args) == 1 else "null"
            rust.append(f"    fn {name}({taken}) {{\n"
                        f'        self.0.send(json!({{ "kind": "{name}", "value": {value} }})).ok();\n    }}')
            kind = core.script(args[0][1]) if args else "null"
            used |= set(re.findall(r"\w+", args[0][1])) if args else set()
            shapes.append(f'{{ kind: "{name}"; value: {kind} }}')
        rust.append("}\n")
        script.append(f"export type {trait} = {' | '.join(shapes)};")
    rust += commands
    names = "".join(f"            $crate::commands::{m[0]},\n" for m in methods)
    rust.append("/// Every command of the core beside those named, as the handler Tauri takes.\n"
                "#[macro_export]\nmacro_rules! handler {\n    ($($own:path),* $(,)?) => {\n"
                f"        tauri::generate_handler![\n{names}            $($own),*\n        ]\n    }};\n}}\n")
    script.append("")
    script += [core.declaration(name) for name in core.reached(used)]
    script += ["export const core = {", *calls, "};\n"]
    return "\n".join(rust), "\n".join(script)


def formatted(text):
    return subprocess.run(["rustfmt", "--edition", "2024"], input=text, text=True,
                          check=True, capture_output=True).stdout


def main():
    checkout(pinned())
    patch()
    rust, script = write(Reader())
    rust = formatted(rust)
    if "--check" in sys.argv:
        stale = [p for p, text in ((COMMANDS, rust), (BINDINGS, script)) if p.read_text() != text]
        if stale:
            sys.exit("out of date, run mobile/scripts/core.py: " + ", ".join(p.name for p in stale))
        return
    COMMANDS.write_text(rust)
    BINDINGS.write_text(script)
    print(f"core: {pinned()[:7]}, {rust.count('#[tauri::command')} commands")


if __name__ == "__main__":
    main()
