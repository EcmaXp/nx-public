{ lib, ... }:
let
  enable = description: lib.mkEnableOption description;
  userOptions = lib.types.attrsOf (
    lib.types.submodule {
      options.enable = lib.mkEnableOption "this user profile";
    }
  );
in
{
  options.nx = {
    roles = {
      desktop.enable = enable "Home Manager desktop profile";
      server.enable = enable "Home Manager server profile";
    };

    users = lib.mkOption {
      type = userOptions;
      default = { };
    };

    home = {
      packages.desktop.enable = enable "desktop package set";
      programs = {
        aerospace.enable = enable "AeroSpace configuration";
        aws.enable = enable "AWS CLI configuration";
        bend.enable = enable "Bend configuration";
        cargo.enable = enable "Cargo configuration";
        claude.code.enable = enable "Claude Code configuration";
        codex.enable = enable "Codex configuration";
        freehand.enable = enable "FreeHand turn status in Rex";
        ghostty.enable = enable "Ghostty configuration";
        git.desktop.enable = enable "desktop Git configuration";
        gnupg.enable = enable "GnuPG configuration";
        gomi.enable = enable "gomi trash configuration";
        locale.enable = enable "locale and CJK width configuration";
        man.enable = enable "manual page configuration";
        micro.enable = enable "micro editor configuration";
        onepassword.enable = enable "1Password SSH agent integration";
        pyp.enable = enable "pyp configuration";
        python.enable = enable "Python environment configuration";
        rex = {
          enable = enable "Rex configuration";
          proxy.enable = enable "Rex Tailscale Serve proxy";
          server.enable = enable "Rex server configuration";
        };
        sidepulse.enable = enable "SidePulse status bar and background service";
        terraform.enable = enable "Terraform configuration";
        tsk.enable = enable "tsk task board integration";
        uv.enable = enable "uv configuration";
        zed.enable = enable "Zed configuration";
      };
      scripts = {
        desktop.enable = enable "desktop scripts";
        users = lib.mkOption {
          type = userOptions;
          default = { };
        };
      };
      secrets = {
        age.enable = enable "desktop age setup";
        users = lib.mkOption {
          type = userOptions;
          default = { };
        };
      };
      standalone.enable = enable "standalone home on a non-NixOS/nix-darwin host";
      shells = {
        desktop.enable = enable "desktop shell defaults";
        aliases = {
          desktop.enable = enable "desktop shell aliases";
          kubectl.enable = enable "kubectl shell aliases";
        };
        path.enable = enable "shell PATH deduplication";
        plugins = {
          atuin.enable = enable "atuin shell integration";
          broot.enable = enable "broot shell integration";
          carapace.enable = enable "carapace shell integration";
          direnv.enable = enable "direnv shell integration";
          eza.enable = enable "eza shell integration";
          fzf.enable = enable "fzf shell integration";
          granted.enable = enable "granted shell integration";
          kubeswitch.enable = enable "kubeswitch shell integration";
          navi.enable = enable "navi shell integration";
          skim.enable = enable "skim shell integration";
          starship.enable = enable "starship shell integration";
          tfswitch.enable = enable "tfswitch shell integration";
          tmux.enable = enable "tmux shell integration";
          watson.enable = enable "watson shell integration";
          yazi.enable = enable "yazi shell integration";
          zellij.enable = enable "zellij shell integration";
          zoxide.enable = enable "zoxide shell integration";
        };
        shortcuts.enable = enable "shell shortcuts";
      };
      users = lib.mkOption {
        type = userOptions;
        default = { };
      };
    };
  };
}
