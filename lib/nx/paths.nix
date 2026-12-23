{ lib, ... }:
{
  mkRelativePath =
    self: homeDirectory: source:
    let
      root = toString self;
      path = toString source;
    in
    if path == root || lib.hasPrefix "${root}/" path then
      "${homeDirectory}/nx${lib.removePrefix root path}"
    else
      throw "lib.nx.mkRelativePath: ${path} is outside the flake ${root}; pass a path literal inside the repository";
}
