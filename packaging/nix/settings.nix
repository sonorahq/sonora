{
  lib,
  pkgs,
  package,
  settings,
}:
let
  toml = pkgs.formats.toml { };

  # The map from each key of the settings.json an older Sonora kept to its place in
  # settings.toml, shared with the app's own import of that file.
  moved = lib.importJSON ../../crates/state/src/settings/legacy-keys.json;
  split = lib.splitString ".";

  # A key counts as spelt the old way when it moved and is set, unless its new place is inside
  # a table of the old name and the value is that table, as with `equalizer`.
  isOld =
    from:
    let
      path = split from;
    in
    moved.${from} != from
    && lib.hasAttrByPath path settings
    && !(lib.hasPrefix "${from}." moved.${from} && lib.isAttrs (lib.getAttrFromPath path settings));
  renamed = lib.filter isOld (lib.attrNames moved);
  dropped = lib.filter (key: !lib.isAttrs settings.${key} && !(moved ? ${key})) (
    lib.attrNames settings
  );
  warnings =
    lib.optional (renamed != [ ]) ''
      programs.sonora.settings uses the key names of the settings.json an older Sonora kept.
      They are applied under their new names for now, but rename them in your configuration:
      ${lib.concatMapStringsSep "\n" (from: "  ${from} -> ${moved.${from}}") renamed}''
    ++ lib.optional (dropped != [ ]) ''
      programs.sonora.settings holds keys settings.toml no longer has, so they are left out:
      ${lib.concatStringsSep ", " dropped}'';

  without =
    path: attrs:
    if lib.length path == 1 then
      removeAttrs attrs path
    else
      attrs // { ${lib.head path} = without (lib.tail path) attrs.${lib.head path}; };
  # The values set under old key names, at their new places.
  fromOld = lib.foldl' (
    acc: from:
    lib.recursiveUpdate acc (
      lib.setAttrByPath (split moved.${from}) (lib.getAttrFromPath (split from) settings)
    )
  ) { } renamed;
  # The rest of the settings, without the old keys and without top-level keys that are not a
  # table, since settings.toml has nothing else at its top. A table only the move emptied goes,
  # while one set empty on purpose stays, since an empty `panels` means empty slots.
  rest = lib.filterAttrs (key: value: lib.isAttrs value && (value != { } || settings.${key} == { })) (
    lib.foldl' (acc: from: without (split from) acc) settings renamed
  );
  # A key already spelt the new way wins over its old spelling.
  generated = toml.generate "sonora-settings.toml" (lib.recursiveUpdate fromOld rest);

  apply = pkgs.writeShellApplication {
    name = "sonora-apply-settings";
    runtimeInputs = [
      pkgs.jq
      pkgs.yj
    ];
    text = ''
      generated=$1
      dir="''${XDG_CONFIG_HOME:-$HOME/.config}/sonora"
      dest="$dir/settings.toml"
      mkdir -p "$dir"
      if [[ -f "$dest" ]]; then
        if ! current=$(yj -tj < "$dest" | jq -S .); then
          echo "sonora: $dest is not valid TOML, so the Nix settings were not applied" >&2
          exit 0
        fi
        merged=$(jq -S -s '.[0] * .[1]' <(printf '%s' "$current") <(yj -tj < "$generated"))
        if [[ "$merged" != "$current" ]]; then
          tmp=$(mktemp "$dest.XXXXXX")
          trap 'rm -f "$tmp"' EXIT
          printf '%s' "$merged" | yj -jtn > "$tmp"
          chmod 600 "$tmp"
          mv "$tmp" "$dest"
        fi
      elif [[ ! -f "$dir/settings.json" ]]; then
        install -m600 "$generated" "$dest"
      fi
    '';
  };
  merge = "${lib.getExe apply} ${generated}";
  alsaPluginDir = pkgs.symlinkJoin {
    name = "sonora-alsa-plugins";
    paths = [
      "${pkgs.pipewire}/lib/alsa-lib"
      "${pkgs.alsa-plugins}/lib/alsa-lib"
    ];
  };
  # The wrapper runs under `bash -e`, so a settings merge that fails still lets Sonora start.
  wrapped = pkgs.symlinkJoin {
    name = "sonora";
    paths = [ package ];
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postBuild = ''
      rm -f $out/bin/sonora
      makeWrapper ${lib.getExe package} $out/bin/sonora \
        ${lib.optionalString pkgs.stdenv.hostPlatform.isLinux "--set ALSA_PLUGIN_DIR ${alsaPluginDir}"} \
        ${lib.optionalString (settings != { }) "--run ${lib.escapeShellArg "${merge} || true"}"}
    '';
  };
in
{
  package = wrapped;
  inherit merge warnings;
}
