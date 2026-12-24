{
  lib,
  craneLib,
  ...
}: let
  cargoToml = fromTOML (builtins.readFile ./Cargo.toml);
  inherit (cargoToml.package) repository version;

  pname = "cyst";
  unfilteredRoot = ./.;
in craneLib.buildPackage {
  inherit pname version;

  src = builtins.path {
    path = lib.fileset.toSource {
      root = unfilteredRoot;
      fileset = lib.fileset.unions [
        (craneLib.fileset.commonCargoSources unfilteredRoot)
        ./assets
      ];
    };
    name = "${pname}-source";
  };

  # `-- ` required to pass arg as value
  cargoTestExtraArgs = "-- " + (lib.concatStringsSep " " [
    # tries to render the TUI and fails
    "--skip=tui_smoke_renders_units_footer_and_exits_cleanly"
  ]);

  meta = {
    inherit (cargoToml.package) description homepage;
    downloadPage = repository;
    license = lib.licenses.agpl3Only;
    maintainers = with lib.maintainers; [ poz ];
    platforms = [
      "aarch64-linux"
      "x86_64-linux"
    ];
    mainProgram = pname;
  };
}
