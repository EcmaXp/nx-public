{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (config.home) homeDirectory;
  ciphertextCheck = pkgs.runCommand "age-secrets-ciphertext" { } ''
    for secret in ${
      lib.escapeShellArgs (lib.mapAttrsToList (_: secret: "${secret.file}") config.age.secrets)
    }; do
      case "$(head -c 34 "$secret")" in
        age-encryption.org/v1* | "-----BEGIN AGE ENCRYPTED FILE-----") ;;
        *)
          echo "$secret is not age ciphertext; if it is a git-lfs pointer, run git lfs pull" >&2
          exit 1
          ;;
      esac
    done
    touch $out
  '';
in
lib.nx.gate config.nx.home.secrets.age {
  home.packages = [
    pkgs.nx.age-plugin-op
    pkgs.age-plugin-se
  ];

  home.extraDependencies = [ ciphertextCheck ];

  age = {
    package = lib.addMetaAttrs { mainProgram = "age"; } (
      pkgs.age.withPlugins (_: lib.nx.agePlugins pkgs)
    );
    identityPaths = lib.mkBefore [
      "${homeDirectory}/.ssh/id_machine"
    ];
  };

  launchd.agents.activate-agenix.config = {
    KeepAlive = lib.mkForce { SuccessfulExit = false; };
    ThrottleInterval = 300;
  };
}
