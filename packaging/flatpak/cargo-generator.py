#!/usr/bin/env python3
"""Run flatpak-cargo-generator with three fixes the Sonora build depends on.

The upstream script lets the workspace entry overwrite every key a member sets, so a member's
`default-features = true` over a workspace `default-features = false` is lost. The vendored
crates then resolve to a different lock and `cargo build --locked` refuses to run.

It also copies a crate out of its git checkout with its symlinks intact. A link that points above
the crate folder, such as the `README.md` gpui includes as its crate docs, then dangles in the
vendor folder and the crate fails to compile.

And it vendors every crate into one folder. gpui takes `async-task` from git at a version that is also on
crates.io, and cargo cannot tell the two apart there, so crates from git get a folder of their own.
"""

import sys

from flatpak_cargo_generator import script


def update_workspace_keys(pkg, workspace):
    """Inline every `workspace = true` dependency under `pkg`, keeping what the member sets."""
    for key, item in list(pkg.items()):
        if not isinstance(item, dict):
            continue
        if key == "target":
            for target in item.values():
                update_workspace_keys(target, workspace)
            continue
        if key in ("dev-dependencies", "build-dependencies"):
            update_workspace_keys(item, (workspace or {}).get("dependencies"))
            continue
        if not workspace or key not in workspace:
            continue

        inherited = workspace[key]
        if "workspace" not in item:
            update_workspace_keys(item, inherited)
            continue

        del item["workspace"]
        if not isinstance(inherited, dict):
            # A package field such as `edition` takes the value, a dependency takes it as its version.
            if item:
                item["version"] = inherited
            else:
                pkg[key] = inherited
            continue
        member_default = item.pop("default-features", item.pop("default_features", False))
        for name, value in inherited.items():
            if name in ("default-features", "default_features"):
                continue
            if name == "features":
                item["features"] = value + item.get("features", [])
            else:
                item.setdefault(name, value)
        # A member can turn default features on over the workspace but never off.
        if inherited.get("default-features", inherited.get("default_features")) is False:
            item["default-features"] = bool(member_default)


GIT_CRATES = f"{script.CARGO_CRATES}-git"
GIT_SOURCES = f"{script.VENDORED_SOURCES}-git"


def vendor_git_crate(get_sources):
    """Wrap the git source step so the crate lands in `GIT_CRATES`, and the copy stores the files its
    symlinks point to.

    Raises when the copy command is not the one this patch knows, so an upstream change cannot
    bring the dangling links back unnoticed.
    """

    async def get_git_package_sources(package, git_repos):
        sources, vendor_entry = await get_sources(package, git_repos)
        copies = 0
        for source in sources:
            if source.get("type") != "shell":
                continue
            commands = [
                command.replace("cp -r ", f"mkdir -p {GIT_CRATES} && cp -rL ", 1).replace(
                    f'"{script.CARGO_CRATES}/', f'"{GIT_CRATES}/', 1
                )
                for command in source["commands"]
            ]
            copies += sum(
                "cp -rL " in command and f'"{GIT_CRATES}/' in command for command in commands
            )
            source["commands"] = commands
        if copies != 1:
            raise RuntimeError(f"cannot patch the crate copy of {package['name']}")
        for source in sources:
            if "dest" in source:
                source["dest"] = source["dest"].replace(script.CARGO_CRATES, GIT_CRATES, 1)
        for entry in vendor_entry.values():
            entry["replace-with"] = GIT_SOURCES
        return sources, vendor_entry | {GIT_SOURCES: {"directory": GIT_CRATES}}

    return get_git_package_sources


script.update_workspace_keys = update_workspace_keys
script.get_git_package_sources = vendor_git_crate(script.get_git_package_sources)

if __name__ == "__main__":
    sys.exit(script.main())
