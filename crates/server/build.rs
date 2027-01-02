//! Embeds the PWA shell under `web/` and the `web.ftl` strings of every locale, and stamps the
//! shell's build version into `sw.js` so an installed client drops the previous cache on update.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let manifest =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets the manifest folder"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets the output"));
    let web = manifest.join("web");
    embed::rerun_if_changed(&web);

    let mut files = Vec::new();
    collect(&web, &web, &mut files);
    files.sort_by(|(one, _), (other, _)| one.cmp(other));

    let mut hasher = DefaultHasher::new();
    for (_, path) in &files {
        fs::read(path)
            .expect("cannot read a web file")
            .hash(&mut hasher);
    }
    let version = format!("{:x}", hasher.finish());

    let staged = out.join("staged");
    fs::create_dir_all(&staged).expect("cannot create the staged folder");
    let mut rows = String::new();
    for (rel, path) in &files {
        embed::rerun_if_changed(path);
        if rel == "sw.js" || rel == "index.html" {
            let source = fs::read_to_string(path).expect("shell file is UTF-8");
            let source = source.replace("__BUILD_VERSION__", &version);
            fs::write(staged.join(rel), source).expect("cannot stage a versioned shell file");
            writeln!(
                rows,
                "    ({rel:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/staged/{rel}\")).as_slice()),"
            )
            .unwrap();
        } else {
            let expr = embed::staged(path);
            writeln!(rows, "    ({rel:?}, include_bytes!({expr}).as_slice()),").unwrap();
        }
    }

    let strings = strings(&manifest);
    let source = format!(
        "pub(crate) static FILES: &[(&str, &[u8])] = &[\n{rows}];\n\n\
         pub(crate) static STRINGS: &[(&str, &[(&str, &str)])] = &[\n{strings}];\n"
    );
    fs::write(out.join("assets.rs"), source).expect("cannot write the web assets");
    println!("cargo:rerun-if-changed=build.rs");
}

/// Walks `dir`, collecting every non-hidden file under `root` by its slash-separated relative path.
fn collect(root: &Path, dir: &Path, found: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .filter_map(|entry| entry.ok())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, found);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .expect("a web file lives under web/")
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            found.push((rel, path));
        }
    }
}

/// Reads plain single-line messages of one Fluent file, skipping multiline and select values.
fn plain_ftl(path: &Path) -> Vec<(String, String)> {
    if !path.is_file() {
        return Vec::new();
    }
    embed::rerun_if_changed(path);
    let source = fs::read_to_string(path).expect("cannot read Fluent file");
    let mut found = Vec::new();
    for line in source.lines() {
        if line.is_empty()
            || line.starts_with([' ', '\t', '#', '{', '[', '-'])
            || line.contains('{')
            || line.contains('}')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if !key.is_empty() && !value.is_empty() {
            found.push((key.to_owned(), value.to_owned()));
        }
    }
    found
}

fn web_ftl(path: &Path) -> Vec<(String, String)> {
    if !path.is_file() {
        return Vec::new();
    }
    embed::rerun_if_changed(path);
    let source = fs::read_to_string(path).expect("cannot read web.ftl");
    let mut found = Vec::new();
    for line in source.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('{') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            panic!("bad line in {}: {line}", path.display());
        };
        let key = key.trim();
        let value = value.trim();
        assert!(
            !value.contains('{'),
            "web.ftl values cannot use placeholders yet: {}",
            path.display()
        );
        found.push((key.to_owned(), value.to_owned()));
    }
    found
}

fn normalized(value: &str) -> String {
    value
        .trim()
        .trim_end_matches(['.', '…'])
        .trim()
        .to_lowercase()
}

/// Reads the `web.ftl` file of every locale in `assets/i18n`, one simple `key = value` per line.
///
/// Locales without a `web.ftl` key reuse the desktop Fluent translation whose English value
/// matches the same text. Missing keys are filled from en-US by the server at request time.
fn strings(manifest: &Path) -> String {
    let locales = manifest
        .parent()
        .expect("the crate sits under crates/")
        .parent()
        .expect("crates/ sits in the workspace")
        .join("assets/i18n");
    let mut folders: Vec<_> = fs::read_dir(&locales)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", locales.display()))
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .collect();
    folders.sort_by_key(|entry| entry.file_name());

    let english_web = web_ftl(&locales.join("en-US/web.ftl"));
    let mut english_by_value = std::collections::HashMap::new();
    let english_folder = locales.join("en-US");
    for entry in fs::read_dir(&english_folder)
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if path.is_file() && path.file_name().is_some_and(|name| name != "web.ftl") {
            for (key, value) in plain_ftl(&path) {
                english_by_value.entry(normalized(&value)).or_insert(key);
            }
        }
    }

    let mut rows = String::new();
    for folder in folders {
        let locale = folder.file_name().to_string_lossy().into_owned();
        let web = web_ftl(&folder.path().join("web.ftl"));
        let web: std::collections::HashMap<String, String> = web.into_iter().collect();
        let mut desktop = std::collections::HashMap::new();
        for entry in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_file() && path.file_name().is_some_and(|name| name != "web.ftl") {
                for (key, value) in plain_ftl(&path) {
                    desktop.insert(key, value);
                }
            }
        }
        writeln!(rows, "    ({locale:?}, &[").unwrap();
        for (key, english) in &english_web {
            let value = if locale == "en-US" {
                Some(english.clone())
            } else if let Some(value) = web.get(key) {
                Some(value.clone())
            } else {
                english_by_value
                    .get(&normalized(english))
                    .and_then(|desktop_key| desktop.get(desktop_key).cloned())
            };
            let Some(value) = value.filter(|value| !value.contains('{')) else {
                continue;
            };
            writeln!(rows, "        ({key:?}, {value:?}),").unwrap();
        }
        writeln!(rows, "    ]),").unwrap();
    }
    rows
}
