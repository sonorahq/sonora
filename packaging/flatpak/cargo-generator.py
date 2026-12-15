#!/usr/bin/env python3
"""Run flatpak-cargo-generator with two fixes the Sonora build depends on.

The upstream script lets the workspace entry overwrite every key a member sets, so a member's
`default-features = true` over a workspace `default-features = false` is lost. The vendored
crates then resolve to a different lock and `cargo build --locked` refuses to run.

It also copies a crate out of its git checkout with its symlinks intact. A link that points above
the crate folder, such as the `README.md` gpui includes as its crate docs, then dangles in the
vendor folder and the crate fails to compile.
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


def copy_through_symlinks(get_sources):
    """Wrap the git source step so the crate copy stores the files its symlinks point to.

    Raises when the copy command is not the one this patch knows, so an upstream change cannot
    bring the dangling links back unnoticed.
    """

    async def get_git_package_sources(package, git_repos):
        sources, vendor_entry = await get_sources(package, git_repos)
        copies = 0
        for source in sources:
            if source.get("type") != "shell":
                continue
            commands = [command.replace("cp -r ", "cp -rL ", 1) for command in source["commands"]]
            copies += sum(new != old for new, old in zip(commands, source["commands"]))
            source["commands"] = commands
        if copies != 1:
            raise RuntimeError(f"cannot patch the crate copy of {package['name']}")
        return sources, vendor_entry

    return get_git_package_sources


script.update_workspace_keys = update_workspace_keys
script.get_git_package_sources = copy_through_symlinks(script.get_git_package_sources)

if __name__ == "__main__":
    sys.exit(script.main())
