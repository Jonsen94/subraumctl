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

          # The feature sets that are checked, read from the root manifest:
          # no features, every bundle that is defined there, and everything a
          # release can contain. Features are meant to be independent, so
          # single features and other hand-picked sets are not checked.
          cargoFeatures = (fromTOML (builtins.readFile ./Cargo.toml)).features;
          bundles = builtins.filter (name: cargoFeatures ? ${name}) [ "default" "desktop" "full" ];
          # `self-update` belongs to no bundle; only release builds turn it on.
          everything = builtins.filter (name: name != "default") (builtins.attrNames cargoFeatures);
          checkSets = [{ name = "none"; features = [ ]; }]
            ++ map (bundle: { name = bundle; features = [ bundle ]; }) bundles
            ++ [{ name = "all"; features = everything; }];

          # Every feature a set turns on, following features that enable others.
          closure = features: lib.unique (lib.concatMap
            (feature: [ feature ] ++ closure (builtins.filter (f: cargoFeatures ? ${f}) (cargoFeatures.${feature} or [ ])))
            features);
          hasMcp = features: builtins.elem "mcp" (closure features);

          # All workspace packages are tested together. The MCP package turns
          # on the `mcp` subcommand of the shared command line definition, so it
          # only takes part when the `mcp` feature is on.
          featureArgs = features:
            "--locked --workspace --no-default-features"
            + lib.optionalString (!hasMcp features) " --exclude subraumctl-mcp"
            + lib.optionalString (features != [ ]) " --features ${lib.concatStringsSep "," features}";

          # Two dependency builds: one with every optional dependency and one
          # with none. A set in between compiles what it is missing itself.
          depsArtifacts = {
            all = craneLib.buildDepsOnly (commonArgs // { cargoExtraArgs = featureArgs everything; });
            none = craneLib.buildDepsOnly (commonArgs // { cargoExtraArgs = featureArgs [ ]; });
          };

          # Cargo arguments and matching dependency artifacts for a feature set.
          argsFor = features: commonArgs // {
            cargoArtifacts = if hasMcp features then depsArtifacts.all else depsArtifacts.none;
            cargoExtraArgs = featureArgs features;
          };

          # Tests (which also build every target) and Clippy for each set.
          featureChecks = lib.listToAttrs (lib.concatMap
            ({ name, features }: [
              (lib.nameValuePair "test-${name}" (craneLib.cargoTest (argsFor features)))
              (lib.nameValuePair "clippy-${name}" (craneLib.cargoClippy (argsFor features // {
                cargoClippyExtraArgs = "--all-targets -- -D warnings";
              })))
            ])
            checkSets);

          # The tests run as flake checks for the feature sets above, so the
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

          subraumctl = mkPackage [ "default" ];
          subraumctl-mcp = mkPackage [ "default" "mcp" ];
          # Everything except self-update, which cannot work in the Nix store.
          subraumctl-full = mkPackage [ "full" ];
        in
        {
          packages = {
            inherit subraumctl subraumctl-mcp subraumctl-full;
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
