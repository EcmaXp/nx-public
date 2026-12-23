_: final: prev: {
  pre-commit =
    (prev.pre-commit.override { dotnet-sdk = final.dotnetCorePackages.sdk_11_0-bin; })
    .overridePythonAttrs
      { dontUsePytestCheck = true; };
}
