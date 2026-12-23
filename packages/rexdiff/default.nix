{ pkgs, lib, ... }:
pkgs.buildGo127Module (finalAttrs: {
  pname = "rexdiff";
  version = "0.5.3";

  src = pkgs.fetchFromGitHub {
    owner = "rednafi";
    repo = "rexdiff";
    tag = "v${finalAttrs.version}";
    hash = "sha256-VOWoVeI3NXrtysubl0J5mSXTaYJwQjfW6vI2eiGkQ34=";
  };

  patches = [ ./beside-agent.patch ];

  vendorHash = "sha256-rHdycT7A66qdLH2QhhL2z0LWr1uHPLw9jidDolOCGN0=";

  subPackages = [ "cmd/rexdiff" ];

  env.CGO_ENABLED = "0";

  ldflags = [
    "-s"
    "-w"
    "-X main.version=${finalAttrs.version}"
  ];

  meta = {
    description = "rexdiff with the agent beside the pane counted as working in its repository";
    homepage = "https://github.com/rednafi/rexdiff";
    license = lib.licenses.mit;
    platforms = lib.platforms.darwin;
    mainProgram = "rexdiff";
  };
})
