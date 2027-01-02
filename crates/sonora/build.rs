use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// The artwork `artwork!` embeds, relative to the workspace's `assets` folder.
const ARTWORK: &[&str] = &[
    "linux/sonora.svg",
    "linux/icons/hicolor/16x16/apps/sonora.png",
    "linux/icons/hicolor/22x22/apps/sonora.png",
    "linux/icons/hicolor/24x24/apps/sonora.png",
    "linux/icons/hicolor/32x32/apps/sonora.png",
    "linux/icons/hicolor/48x48/apps/sonora.png",
    "linux/icons/hicolor/64x64/apps/sonora.png",
    "linux/icons/hicolor/128x128/apps/sonora.png",
    "linux/icons/hicolor/256x256/apps/sonora.png",
    "linux/icons/hicolor/512x512/apps/sonora.png",
    "macos/sonora.svg",
    "macos/sonora.icns",
    "tray/music-note-18.png",
    "tray/music-note-36.png",
    "tray/music-note-48.png",
    "tray/music-note-64.png",
    "tray/music-note-96.png",
    "tray/template-18.png",
    "tray/template-36.png",
    "windows/sonora.svg",
];

fn main() {
    branch();
    fonts();
    artwork();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/windows/sonora.ico"
        );
        println!("cargo:rerun-if-changed={icon}");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(icon);
        resource.set("ProductName", "Sonora");
        resource.set("FileDescription", "Sonora");
        resource.compile().expect("cannot embed the windows icon");
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            // The portable executable runs from Downloads, where a file a website saved could pass
            // for one of the system's libraries.
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        }
    }
}

fn fonts() {
    let assets = workspace().join("assets/fonts");

    let faces = embed::folder(&assets, "ttf");
    let embedded = embed::embedded(&faces, |item| format!("fonts/{}.ttf", item.name));
    let source = format!("const FONTS: &[(&str, &[u8])] = {embedded};\n");

    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets the output")).join("fonts.rs");
    fs::write(&out, source).expect("cannot write the font registry");
    println!("cargo:rerun-if-changed=build.rs");
}

/// Stages the artwork into `OUT_DIR`, where `artwork!` embeds it from. Embedding the copies instead
/// of the files under `assets` keeps a target directory copied to another checkout fresh, since
/// cargo records an embedded file outside the crate by its absolute path.
fn artwork() {
    let assets = workspace().join("assets");
    for file in ARTWORK {
        let file = assets.join(file);
        embed::rerun_if_changed(&file);
        embed::staged(&file);
    }
}

/// The workspace root, reached through the crate's own manifest directory without touching the
/// filesystem, since `canonicalize` fails on a shared drive inside a Windows VM. Keeping the
/// manifest directory in the path lets cargo record every file this script reads relative to the
/// crate, so a target directory copied to another checkout stays fresh.
fn workspace() -> PathBuf {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo names the crate"));
    manifest.join("..").join("..")
}

/// Compiles the checkout's branch into a debug build as `SONORA_BRANCH`, where the title bar's dev
/// badge shows it. The branch comes from `SONORA_BRANCH` set for the build, else from
/// `RBUILD_BRANCH`, which rbuild sets on the buildbox where the copy has no `.git`, else from git.
/// Empty values are skipped. A release build, a detached head or a missing git leave it unset.
fn branch() {
    if env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_none() {
        return;
    }

    println!("cargo:rerun-if-env-changed=SONORA_BRANCH");
    println!("cargo:rerun-if-env-changed=RBUILD_BRANCH");

    // HEAD is rewritten when another branch is checked out, in a worktree as in the main checkout.
    if let Some(head) = git(&["rev-parse", "--path-format=absolute", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    let branch = variable("SONORA_BRANCH")
        .or_else(|| variable("RBUILD_BRANCH"))
        .or_else(|| git(&["symbolic-ref", "--quiet", "--short", "HEAD"]));
    if let Some(branch) = branch {
        println!("cargo:rustc-env=SONORA_BRANCH={branch}");
    }
}

/// Reads an environment variable the build was given, or `None` when it is unset or empty.
fn variable(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// Runs git in the crate's folder and returns its trimmed output, or `None` when git is missing,
/// the source is not a checkout or the command fails.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(env::var_os("CARGO_MANIFEST_DIR")?)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (output.status.success() && !text.is_empty()).then(|| text.to_owned())
}
