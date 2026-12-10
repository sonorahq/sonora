{
  lib,
  pkgs,
  package,
  settings,
}:
let
  toml = pkgs.formats.toml { };
  generated = toml.generate "sonora-settings.toml" settings;

  # The map from each key of the settings.json an older Sonora kept to its place in
  # settings.toml, shared with the app's own import of that file.
  moved = lib.importJSON ../../crates/state/src/settings/legacy-keys.json;

  # A key counts as spelt the old way when it moved and the value under its old name is not
  # already the table of the same name, as with `equalizer`.
  isOld =
    from:
    let
      path = lib.splitString "." from;
    in
    moved.${from} != from
    && lib.hasAttrByPath path settings
    && !(lib.length path == 1 && lib.isAttrs (lib.getAttrFromPath path settings));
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

  # Moves keys still spelt the settings.json way into their tables and drops every top-level
  # key that is not a table, since settings.toml has nothing else at its top. A key already
  # spelt the new way wins over its old spelling.
  translate = pkgs.writeText "sonora-settings.jq" ''
    def moved: ${builtins.toJSON moved};
    . as $file
    | [
        moved | to_entries[] | select(.key != .value)
        | (.key | split(".")) as $from
        | ($file | try getpath($from) catch null) as $value
        | select($value != null and (($from | length) > 1 or ($value | type) != "object"))
        | {from: $from, to: (.value | split(".")), value: $value}
      ] as $found
    | (reduce $found[] as $move ({}; setpath($move.to; $move.value))) as $renamed
    | (reduce $found[] as $move ($file; delpaths([$move.from])))
    | with_entries(select((.value | type) == "object" and (.value | length) > 0))
    | $renamed * .
  '';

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
      wanted=$(yj -tj < "$generated" | jq -S -f ${translate})
      write() {
        tmp=$(mktemp "$dest.XXXXXX")
        trap 'rm -f "$tmp"' EXIT
        printf '%s' "$1" | yj -jtn > "$tmp"
        chmod 600 "$tmp"
        mv "$tmp" "$dest"
      }
      if [[ -f "$dest" ]]; then
        if ! current=$(yj -tj < "$dest" | jq -S .); then
          echo "sonora: $dest is not valid TOML, so the Nix settings were not applied" >&2
          exit 0
        fi
        merged=$(printf '%s' "$current" | jq -S -f ${translate} | jq -S --argjson wanted "$wanted" '. * $wanted')
        if [[ "$merged" != "$current" ]]; then
          write "$merged"
        fi
      elif [[ ! -f "$dir/settings.json" ]]; then
        write "$wanted"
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
