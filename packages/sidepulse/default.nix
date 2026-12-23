{ pkgs, lib, ... }:
let
  py = pkgs.python3Packages;
  pyobjc-framework-ScriptingBridge = py.buildPythonPackage rec {
    pname = "pyobjc-framework-ScriptingBridge";
    version = "11.1";
    format = "wheel";
    src = pkgs.fetchPypi {
      pname = "pyobjc_framework_scriptingbridge";
      inherit version format;
      dist = "cp313";
      python = "cp313";
      abi = "cp313";
      platform = "macosx_10_13_universal2";
      hash = "sha256-wroK09Pk48akP+PoSrAsXE50AAu28TCuR7+Co9zUr5g=";
    };
    dependencies = with py; [
      pyobjc-core
      pyobjc-framework-Cocoa
    ];
    pythonImportsCheck = [ "ScriptingBridge" ];
  };
in
py.buildPythonApplication rec {
  pname = "sidepulse";
  version = "1.20261122";
  pyproject = true;

  src = pkgs.fetchFromGitHub {
    owner = "inteliwear";
    repo = "sidepulse";
    rev = "4ebe1a3849c8098b87e7ef9436d9d2f875df8e46";
    hash = "sha256-0Bx3x4FK+1plREVWaInLGEF9J7yNOY/lvPRs5cWq3u4=";
  };

  build-system = with py; [
    setuptools
    setuptools-scm
  ];

  env.SETUPTOOLS_SCM_PRETEND_VERSION_FOR_SIDEPULSE = version;

  dependencies = with py; [
    libusb-package
    pyobjc-framework-Cocoa
    pyobjc-framework-Quartz
    pyobjc-framework-WebKit
    pyobjc-framework-ScriptingBridge
    qrcode
    tomlkit
    watchdog
  ];

  pythonRelaxDeps = [ "tomlkit" ];

  patches = [ ./status-history-cap.patch ];

  postPatch = ''
    substituteInPlace src/sidepulse/status_bar_launch.py \
      --replace-fail 'command = [executable, "-m", "sidepulse", "status-bar", "--foreground"]' \
                     'command = ["${placeholder "out"}/bin/sidepulse", "status-bar", "--foreground"]'
  '';

  doCheck = false;
  pythonImportsCheck = [
    "sidepulse"
    "sidepulse.cli"
    "sidepulse.service"
    "sidepulse.usb_control"
  ];

  meta = with lib; {
    description = "CLI and menu-bar app that drives SidePulse LED devices from AI agent hook state";
    homepage = "https://sidepulse.io";
    license = licenses.mit;
    platforms = platforms.darwin;
    mainProgram = "sidepulse";
  };
}
