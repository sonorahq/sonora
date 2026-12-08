{
  lib,
  pkgs,
  package,
  settings,
}:
let
  toml = pkgs.formats.toml { };
  generated = toml.generate "sonora-settings.toml" settings;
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
        current=$(yj -tj < "$dest" | jq -S .)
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
  wrapped = pkgs.symlinkJoin {
    name = "sonora";
    paths = [ package ];
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postBuild = ''
      rm -f $out/bin/sonora
      makeWrapper ${lib.getExe package} $out/bin/sonora \
        ${lib.optionalString pkgs.stdenv.hostPlatform.isLinux "--set ALSA_PLUGIN_DIR ${alsaPluginDir}"} \
        ${lib.optionalString (settings != { }) "--run ${lib.escapeShellArg merge}"}
    '';
  };
in
{
  package = wrapped;
  inherit merge;
}
