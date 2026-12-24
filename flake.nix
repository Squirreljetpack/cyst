{
  description = "systemd TUI and CLI";

  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst";
    crane.url = "github:ipetkov/crane";
  };

  outputs = { self, nixpkgs, crane, ... }: let
    name = "cyst";
    systems = nixpkgs.lib.systems.flakeExposed;

    eachSystem = f: nixpkgs.lib.genAttrs systems
      (system: f system nixpkgs.legacyPackages.${system});
  in {
    packages = eachSystem (
      system: pkgs: {
        ${name} = self.packages.${system}.default;

        default = pkgs.callPackage ./package.nix {
          craneLib = crane.mkLib pkgs;
        };
      }
    );

    devShells = eachSystem (
      system: pkgs: {
        ${name} = self.devShells.${system}.default;

        default = (crane.mkLib pkgs).devShell {
          inherit name;

          packages = with pkgs; [
            rust-analyzer
            clippy
          ];

          inputsFrom = [ self.packages.${system}.${name} ];
        };
      }
    );
  };
}
