{ config, pkgs, ... }:

let
  state = "/var/lib/pibox";
  user = config.users.users.agent;

  settings = pkgs.writeText "pi-settings.json" (
    builtins.toJSON {
      lastChangelogVersion = pkgs.pi-coding-agent.version;
    }
  );

  uvPython = pkgs.writeText "uv-python-version" "3.15\n";

  models = pkgs.writeText "pi-models.json" (
    builtins.toJSON {
      providers.ollama = {
        api = "openai-completions";
        apiKey = "ollama";
        baseUrl = "http://ollama.internal:11434/v1";
      };
    }
  );

  applySeccomp = pkgs.stdenv.mkDerivation {
    pname = "apply-seccomp";
    inherit (pkgs.sandbox-runtime) version src;
    sourceRoot = "${pkgs.sandbox-runtime.src.name}/vendor/seccomp-src";
    nativeBuildInputs = [ pkgs.xxd ];
    buildInputs = [ pkgs.libseccomp ];
    buildPhase = ''
      runHook preBuild
      $CC -O2 -o generate seccomp-unix-block.c -lseccomp
      ./generate unix.bpf ${pkgs.stdenv.hostPlatform.parsed.cpu.name} unix
      ./generate namespaces.bpf ${pkgs.stdenv.hostPlatform.parsed.cpu.name} namespaces
      {
        echo 'static const unsigned char unix_block_bpf[] = {'
        xxd -i < unix.bpf
        echo '};'
        echo 'static const unsigned char namespace_block_bpf[] = {'
        xxd -i < namespaces.bpf
        echo '};'
      } > unix-block-bpf.h
      $CC -O2 -I. -o apply-seccomp apply-seccomp.c
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      install -Dm755 apply-seccomp $out/bin/apply-seccomp
      runHook postInstall
    '';
  };

  srtSettings = pkgs.writeText "srt-settings.json" (
    builtins.toJSON {
      network = {
        allowedDomains = [
          "ollama.internal:11434"
          "127.0.0.2:11434"
        ];
        deniedDomains = [ ];
        httpProxyPort = config.services.tinyproxy.settings.Port;
      };
      filesystem = {
        denyRead = [ state ];
        allowWrite = [
          "/workspace"
          "/tmp"
          user.home
        ];
        denyWrite = [ ];
      };
      seccomp.applyPath = "${applySeccomp}/bin/apply-seccomp";
    }
  );

  pibox-exec = pkgs.writeShellApplication {
    name = "pibox-exec";
    runtimeInputs = [
      pkgs.bubblewrap
      pkgs.coreutils
      pkgs.jq
      pkgs.sandbox-runtime
      pkgs.util-linux
    ];
    text = ''
      rules=$(mktemp ${state}/run/srt.XXXXXX)
      trap 'rm -f "$rules"' EXIT

      workspace=$(findmnt -no FSROOT /workspace | sha256sum | cut -c1-16)
      sessions=${state}/sessions/$workspace
      home=${state}/homes/$workspace
      mkdir -p "$sessions" "$home"
      jq --arg sessions "$sessions" \
        '.filesystem.allowWrite += [$sessions] | .filesystem.allowRead = [$sessions]' \
        ${srtSettings} > "$rules"

      conf=$home/.pi/agent
      mkdir -p "$conf"
      if ! jq -e --slurpfile m ${state}/models.json '
        ($m[0] | select(type == "array" and length > 0 and all(.[]; type == "object" and (.id | type) == "string"))) as $list
        | .providers.ollama.models = ($list | map(
            {id}
            + (if (.contextWindow | type) == "number" then {contextWindow} else {} end)
            + (if (.input | type) == "array" and all(.input[]; . == "text" or . == "image") then {input} else {} end)
            + (if (.reasoning | type) == "boolean" then {reasoning} else {} end)
          ))
      ' ${models} >"$conf/models.json" 2>/dev/null; then
        install -m644 ${models} "$conf/models.json"
      fi
      install -Dm644 ${uvPython} "$home/.config/uv/.python-version"
      if [ ! -e "$conf/settings.json" ]; then
        install -Dm644 ${settings} "$conf/settings.json"
      fi
      export HOME=${user.home}
      export PI_CODING_AGENT_SESSION_DIR="$sessions"
      export PI_OFFLINE=1
      export PI_TELEMETRY=0
      export NODE_USE_ENV_PROXY=1
      bwrap --dev-bind / / --bind "$home" ${user.home} -- srt --settings "$rules" -- env PATH="$HOME/.local/share/mise/shims:$PATH" "$@"
    '';
  };

  pibox = pkgs.writeShellApplication {
    name = "pibox";
    runtimeInputs = [
      pibox-exec
      pkgs.pi-coding-agent
    ];
    text = ''
      exec pibox-exec pi "$@"
    '';
  };
in
{
  environment.systemPackages = [
    pibox
    pibox-exec
  ];

  systemd.tmpfiles.rules = [
    "d ${state}/homes 0700 ${user.name} ${user.group} -"
    "d ${state}/run 0700 ${user.name} ${user.group} -"
    "d ${state}/sessions 0700 ${user.name} ${user.group} -"
  ];
}
