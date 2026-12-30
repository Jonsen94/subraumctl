{
  description = "subraumctl - MQTT CLI/TUI for the subraum";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    flake-parts.url = "github:hercules-ci/flake-parts";
    crane.url = "github:ipetkov/crane";
    treefmt-nix.url = "github:numtide/treefmt-nix";
    treefmt-nix.inputs.nixpkgs.follows = "nixpkgs";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs @ { flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [ "x86_64-linux" "aarch64-linux" ];

      imports = [ inputs.treefmt-nix.flakeModule ];

      perSystem = { system, lib, ... }:
        let
          pkgs = import inputs.nixpkgs {
            inherit system;
            overlays = [ inputs.rust-overlay.overlays.default ];
          };

          rustTarget = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          craneLib = (inputs.crane.mkLib pkgs).overrideToolchain rustTarget;
          src = craneLib.cleanCargoSource ./.;

          commonArgs = {
            inherit src;
            strictDeps = true;
            SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
            nativeBuildInputs = with pkgs; [
              cmake
              pkg-config
            ];
            buildInputs = with pkgs; [
              openssl
              paho-mqtt-c
            ];
          };

          # Every Cargo feature of the `subraumctl` package except `default`,
          # read from the manifest so a new feature is checked without touching
          # this file.
          cargoFeatures = removeAttrs (fromTOML (builtins.readFile ./Cargo.toml)).features [ "default" ];
          featureNames = builtins.attrNames cargoFeatures;
          # Only features that pull in a crates.io dependency change what the
          # dependency build compiles; all other feature sets share its
          # artifacts. `mcp` brings in rmcp.
          depFeatureNames = lib.intersectLists [ "mcp" ] featureNames;

          # Every subset of a list, keeping the order of its elements.
          subsets = lib.foldr (x: acc: acc ++ map (set: [ x ] ++ set) acc) [ [ ] ];

          # All workspace packages are tested together. The MCP package turns
          # on the `mcp` subcommand of the shared command line definition, so it
          # only takes part when the `mcp` feature is on.
          featureArgs = features:
            "--locked --workspace --no-default-features"
            + lib.optionalString (!builtins.elem "mcp" features) " --exclude subraumctl-mcp"
            + lib.optionalString (features != [ ]) " --features ${lib.concatStringsSep "," features}";
          featureSetName = features:
            if features == [ ] then "no-features" else lib.concatStringsSep "-" features;

          # One dependency build per set of dependency-changing features.
          depsArtifacts = lib.listToAttrs (map
            (features: lib.nameValuePair (featureSetName features) (craneLib.buildDepsOnly (commonArgs // {
              cargoExtraArgs = featureArgs features;
            })))
            (subsets depFeatureNames));

          # Cargo arguments and matching dependency artifacts for a feature set.
          argsFor = features: commonArgs // {
            cargoArtifacts = depsArtifacts.${featureSetName (lib.intersectLists depFeatureNames features)};
            cargoExtraArgs = featureArgs features;
          };

          # Tests (which also build every target) and Clippy for every
          # combination of features.
          featureChecks = lib.listToAttrs (lib.concatMap
            (features:
              let name = featureSetName features; in [
                (lib.nameValuePair "test-${name}" (craneLib.cargoTest (argsFor features)))
                (lib.nameValuePair "clippy-${name}" (craneLib.cargoClippy (argsFor features // {
                  cargoClippyExtraArgs = "--all-targets -- -D warnings";
                })))
              ])
            (subsets featureNames));

          # The tests run as flake checks for every feature combination, so the
          # packages do not repeat them.
          mkPackage = features: craneLib.buildPackage (argsFor features // {
            doCheck = false;

            postFixup = ''
              mkdir -p $out/share/man/man1
              $out/bin/subraumctl man --output-dir $out/share/man/man1

              mkdir -p $out/share/bash-completion/completions
              $out/bin/subraumctl completions bash \
                > $out/share/bash-completion/completions/subraumctl

              mkdir -p $out/share/zsh/site-functions
              $out/bin/subraumctl completions zsh \
                > $out/share/zsh/site-functions/_subraumctl

              mkdir -p $out/share/fish/vendor_completions.d
              $out/bin/subraumctl completions fish \
                > $out/share/fish/vendor_completions.d/subraumctl.fish
            '';

            meta = {
              description = "MQTT CLI/TUI for the subraum";
              mainProgram = "subraumctl";
              license = lib.licenses.wtfpl;
            };
          });

          subraumctl = mkPackage [ "strichliste" ];
          subraumctl-mcp = mkPackage [ "mcp" "strichliste" ];
        in
        {
          packages = {
            inherit subraumctl subraumctl-mcp;
            default = subraumctl;
          };

          apps.default = {
            type = "app";
            program = "${subraumctl}/bin/subraumctl";
            meta.description = subraumctl.meta.description;
          };

          # treefmt-nix adds the formatting check.
          checks = featureChecks // {
            inherit subraumctl subraumctl-mcp;
          };

          devShells.default = pkgs.mkShell {
            inputsFrom = [ subraumctl ];
            packages = with pkgs; [
              cargo
              clippy
              rust-analyzer
              rustfmt
              cmake
              pkg-config
              openssl
            ];
          };

          treefmt = {
            projectRootFile = "flake.nix";
            programs = {
              rustfmt.enable = true;
              nixpkgs-fmt.enable = true;
            };
          };
        };
    };
}
