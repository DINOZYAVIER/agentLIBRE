{
  description = "agentLIBRE (agl): a free and open-source agentic system";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # The engine that comes with the package (AGL-052).
  inputs.llama-cpp.url = "github:ggml-org/llama.cpp/v1.1.0";
  # The Functions that come with the package (AGL-053).
  inputs.functions = {
    url = "github:DINOZYAVIER/agentLIBRE-functions";
    flake = false;
  };

  # Strata, upstream and the RDNA3 fork, and the llama.cpp both pin
  # (`LLAMA_CPP_COMMIT` of their setup.py): packages of agl's own (AGL-089, D7).
  inputs.strata = {
    url = "github:Niko1221/Strata/c77572806996349b49995e4f98d41b5294d36a21";
    flake = false;
  };
  inputs.strata-rdna3 = {
    url = "github:nicejunjie/Strata-rdna3/fd0d96d19f7644c000193e3d53402835baba513f";
    flake = false;
  };
  inputs.strata-llama-cpp = {
    url = "github:ggml-org/llama.cpp/3cf03257f219afbe7334045ff7c6a06ac68c627d";
    flake = false;
  };

  # NixOS on Windows, for the system of `nixosConfigurations.wsl` (AGL-056): the
  # release, on the nixpkgs of its own, as it does not follow nixos-unstable.
  inputs.nixos-wsl.url = "github:nix-community/NixOS-WSL/2605.7.2";

  outputs =
    {
      self,
      nixpkgs,
      llama-cpp,
      functions,
      nixos-wsl,
      strata,
      strata-rdna3,
      strata-llama-cpp,
    }:
    let
      # Linux on x86-64, also in WSL (AGL-057, D6).
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      lib = pkgs.lib;
      # The name and the description from the terminal's crate, the version
      # of the workspace, one for both crates (AGL-067, D2).
      cargo = lib.importTOML ./crates/agentlibre-terminal/Cargo.toml;
      cargoVersion = (lib.importTOML ./Cargo.toml).workspace.package.version;
      # A release carries a plain version; develop carries the next one with
      # `-develop`, and its build adds the date of its commit and names the
      # commit (AGL-157, D1-D5).
      develop = lib.hasSuffix "-develop" cargoVersion;
      date = self.lastModifiedDate;
      version =
        if develop then
          "${cargoVersion}-${builtins.substring 0 4 date}-${builtins.substring 4 2 date}-${builtins.substring 6 2 date}"
        else
          cargoVersion;
      rev = self.shortRev or self.dirtyShortRev or "unknown";

      # The helper programs agl runs by their absolute paths (AGL-040;
      # AGL-039, D15). systemd-run and systemctl stay the system's (AGL-039,
      # D16); the engines are below (AGL-052).
      tools = pkgs.runCommand "agentLIBRE-tools" { } ''
        mkdir -p $out/bin
        ln -s ${pkgs.bash}/bin/bash $out/bin/bash
        ln -s ${pkgs.git}/bin/git $out/bin/git
        ln -s ${pkgs.curl}/bin/curl $out/bin/curl
        ln -s ${pkgs.coreutils}/bin/sha256sum $out/bin/sha256sum
        ln -s ${pkgs.ffmpeg}/bin/ffmpeg $out/bin/ffmpeg
        ln -s ${pkgs.ffmpeg}/bin/ffprobe $out/bin/ffprobe
        ln -s ${pkgs.wl-clipboard}/bin/wl-paste $out/bin/wl-paste
        ln -s ${pkgs.step-cli}/bin/step $out/bin/step
      '';

      # Strata for the RDNA3 card (AGL-089, D7, D8): upstream and the fork.
      strataPackage =
        pname: input: rdna3:
        pkgs.callPackage ./pkgs/strata.nix {
          inherit pname rdna3;
          version = input.shortRev or "unknown";
          src = input;
          llamaCpp = strata-llama-cpp;
        };

      # Only what the build reads: a change of the docs does not rebuild.
      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./crates
          ./splash
          ./nix
        ];
      };

      # llama-server of the pinned version. Outside NixOS it finds no Vulkan
      # driver of the system, and none of them works from the store (AGL-052,
      # measured on Ubuntu): it takes Mesa from the store, on AMD and Intel
      # (AGL-057, D6).
      linuxEngine = pkgs.writeShellScriptBin "llama-server" ''
        if [ -z "''${VK_DRIVER_FILES:-}" ] && [ ! -d /run/opengl-driver ]; then
          export VK_DRIVER_FILES=${pkgs.mesa}/share/vulkan/icd.d/radeon_icd.x86_64.json:${pkgs.mesa}/share/vulkan/icd.d/intel_icd.x86_64.json
        fi
        exec ${llama-cpp.packages.${system}.vulkan}/bin/llama-server "$@"
      '';

      # The official Windows release of the same commit as v1.1.0, for WSL,
      # which runs it from the store (AGL-052, D9).
      windowsEngine = pkgs.runCommand "llama-server-windows-b12774"
        {
          src = pkgs.fetchzip {
            url = "https://github.com/ggml-org/llama.cpp/releases/download/b12774/llama-b12774-bin-win-vulkan-x64.zip";
            hash = "sha256-HCAq3hQPyi8To7Lsd08Zu5bBxbCNdLipgyvKbxJCG20=";
            stripRoot = false;
          };
        }
        ''
          mkdir -p $out/bin
          cp -r $src/. $out/bin/
          chmod -R u+w,a+rx $out/bin
        '';

      # agl with the engine of a machine: the one build, wrapped (AGL-052).
      withEngine =
        name: engine:
        pkgs.runCommand name
          {
            nativeBuildInputs = [ pkgs.makeWrapper ];
            meta = agl.meta;
          }
          ''
            mkdir -p $out/bin
            for bin in agl agentLIBRE; do
              makeWrapper ${agl}/bin/$bin $out/bin/$bin \
                --set AGENTLIBRE_ENGINES ${engine}/bin
            done
            ln -s ${agl}/share $out/share
          '';

      agl = pkgs.rustPlatform.buildRustPackage {
        pname = cargo.package.name;
        inherit version;
        inherit src;
        cargoLock.lockFile = ./Cargo.lock;
        # The VAD of the dictation links the system's onnxruntime, and
        # takes it dynamically (AGL-171, D2).
        buildInputs = [ pkgs.onnxruntime ];
        ORT_LIB_LOCATION = pkgs.onnxruntime;
        ORT_PREFER_DYNAMIC_LINK = "1";
        nativeBuildInputs = [ pkgs.makeWrapper ];
        # The tests make git repositories of their own, the agent's bash
        # runs tmux in one of them, and they evaluate Functions and settings
        # with the evaluator of the system (AGL-039, D38).
        nativeCheckInputs = [
          pkgs.git
          pkgs.tmux
          pkgs.nix
        ];
        # The build's terminal would page `git log` through a `less` the
        # sandbox does not have; the evaluations need no store.
        preCheck = ''
          export AGENTLIBRE_TOOLS=${tools}/bin
          export AGENTLIBRE_NIX=$PWD/nix
          export HOME=$TMPDIR
          export GIT_PAGER=cat
          export NIX_REMOTE=dummy://
        '';
        # The built-ins go with the package (AGL-039, D7); the wrapper names
        # them and the tools, and leaves PATH alone (AGL-039, D15).
        postInstall = ''
          mkdir -p $out/share/agentLIBRE
          cp -r nix $out/share/agentLIBRE/nix
          for bin in agl agentLIBRE; do
            wrapProgram $out/bin/$bin \
              --set AGENTLIBRE_TOOLS ${tools}/bin \
              --set AGENTLIBRE_NIX $out/share/agentLIBRE/nix \
              --set AGENTLIBRE_FUNCTIONS ${functions} \
              --set AGENTLIBRE_VERSION ${version} \
              ${lib.optionalString develop "--set AGENTLIBRE_REV ${rev}"}
          done
        '';
        meta = {
          description = cargo.package.description;
          license = lib.licenses.lgpl3Plus;
          mainProgram = "agl";
          platforms = [ system ];
        };
      };
    in
    {
      # The `agl` argument of the Functions and the settings: the built-in
      # policies, formats and models, and the Functions of the repository
      # agentLIBRE-functions (AGL-039, D7, D35; AGL-053).
      lib = import ./nix { inherit functions; };

      packages.${system} = {
        # Linux with its own server.
        default = withEngine "agentLIBRE" linuxEngine;
        # NixOS-WSL, where the server runs on Windows (AGL-052, D10).
        wsl = withEngine "agentLIBRE-wsl" windowsEngine;
        # A machine whose server is outside it (AGL-052, D4).
        outside = agl;
        inherit tools;
        strata = strataPackage "strata" strata false;
        strata-rdna3 = strataPackage "strata-rdna3" strata-rdna3 true;
      };

      # agl on a NixOS of one's own (AGL-056, D2).
      nixosModules.default = import ./nixos/module.nix { packages = self.packages.${system}; };

      # The daemon as a home-manager user service (AGL-120, D4). agl is not
      # a NixOS daemon — it reads its socket under XDG_RUNTIME_DIR — so the
      # unit lives in the home; the consumer brings their own home-manager.
      homeManagerModules.default = import ./home-manager/module.nix;

      # A whole NixOS-WSL system with agl (AGL-056, D4).
      nixosConfigurations.wsl = nixos-wsl.inputs.nixpkgs.lib.nixosSystem {
        inherit system;
        modules = [
          nixos-wsl.nixosModules.default
          self.nixosModules.default
          ./nixos/wsl.nix
        ];
      };

      apps.${system} = {
        # The known vulnerabilities of `Cargo.lock`, by hand (AGL-058, D16):
        # the database changes with no commit, so it is no part of `checks`.
        audit = {
          type = "app";
          program = "${pkgs.writeShellScript "agentLIBRE-audit" ''
            exec ${pkgs.cargo-audit}/bin/cargo-audit audit --file ${./Cargo.lock} "$@"
          ''}";
        };

        # A release in one command (AGL-158): `nix run .#release -- <next>`.
        # The Nix that runs it checks the flake; git signs with ssh-keygen.
        release = {
          type = "app";
          program = lib.getExe (
            pkgs.writeShellApplication {
              name = "agentLIBRE-release";
              runtimeInputs = [
                pkgs.git
                pkgs.openssh
                pkgs.cargo
                pkgs.coreutils
                pkgs.gnused
                pkgs.gnugrep
              ];
              text = builtins.readFile ./pkgs/release.sh;
            }
          );
        };
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = [
          pkgs.cargo
          pkgs.rustc
          pkgs.clippy
          pkgs.rustfmt
          pkgs.git
        ];
        # The VAD's onnxruntime, as the package links it (AGL-171, D2).
        buildInputs = [ pkgs.onnxruntime ];
        ORT_LIB_LOCATION = pkgs.onnxruntime;
        ORT_PREFER_DYNAMIC_LINK = "1";
        AGENTLIBRE_TOOLS = "${tools}/bin";
        AGENTLIBRE_FUNCTIONS = "${functions}";
        # The checkout's built-ins, so a change of them is seen without a
        # build (AGL-039, D7).
        shellHook = ''
          export AGENTLIBRE_NIX="$(git rev-parse --show-toplevel)/nix"
        '';
      };

      checks.${system} = {
        # The build and `cargo test`.
        package = agl;
        # The pinned Functions all load, on the package's own `agl`, and one is
        # the default (AGL-053, D8). A line of `function list` with no kind in it
        # is the error of a Function that does not load.
        functions = pkgs.runCommand "${cargo.package.name}-functions"
          { nativeBuildInputs = [ pkgs.git pkgs.nix ]; }
          ''
            export HOME=$TMPDIR NIX_REMOTE=dummy:// GIT_PAGER=cat
            mkdir project && cd project && git init -q
            ${agl}/bin/agl function list > list
            cat list
            want=$(ls ${functions}/functions | wc -l)
            test "$want" -gt 0
            # A strata Function loads with no Strata installed (AGL-089, D20).
            test "$(grep -cE ' (llama|strata) ' list)" = "$want"
            test "$(wc -l < list)" = "$want"
            grep -q '^\* .* llama ' list
            touch $out
          '';
        # Every built-in Function says what it is made for (AGL-089, D12, D14).
        functions-described =
          let
            undescribed = lib.filter (name: !(self.lib.functions.${name} ? description)) (
              lib.attrNames self.lib.functions
            );
          in
          if undescribed == [ ] then
            pkgs.runCommand "${cargo.package.name}-functions-described" { } "touch $out"
          else
            throw "built-in Functions with no description: ${lib.concatStringsSep ", " undescribed}";
        # The Strata packages build (AGL-089, D7).
        inherit (self.packages.${system}) strata strata-rdna3;
        # The module on a plain NixOS and on NixOS-WSL: the right package, and
        # `wslinfo` only where there is a WSL (AGL-056).
        module =
          let
            plain = nixpkgs.lib.nixosSystem {
              inherit system;
              modules = [
                self.nixosModules.default
                {
                  programs.agl.enable = true;
                  boot.loader.grub.enable = false;
                  fileSystems."/" = {
                    device = "none";
                    fsType = "tmpfs";
                  };
                  system.stateVersion = "26.05";
                }
              ];
            };
            names = configuration: map lib.getName configuration.config.environment.systemPackages;
            wsl = self.nixosConfigurations.wsl.config;
            # With Strata asked for (AGL-089, D20): agl wrapped once more, the
            # plain package not installed beside it.
            withStrata = plain.extendModules { modules = [ { programs.agl.strata = [ "rdna3" ]; } ]; };
            ok =
              plain.config.programs.agl.package == self.packages.${system}.default
              && plain.config.hardware.graphics.enable
              && !(builtins.elem "wslinfo" (names plain))
              && wsl.programs.agl.package == self.packages.${system}.wsl
              && builtins.elem "wslinfo" (names self.nixosConfigurations.wsl)
              && builtins.elem "wslpath" (names self.nixosConfigurations.wsl)
              && builtins.elem "agentLIBRE-strata" (names withStrata)
              && !(builtins.elem "agentLIBRE" (names withStrata))
              && builtins.elem "agentLIBRE" (names plain);
          in
          assert ok;
          pkgs.runCommand "${cargo.package.name}-module" { } "touch $out";
        # The home-module daemon unit, evaluated alone: home-manager is not
        # an input here, so its `systemd.user.services` option is stubbed.
        # Checks that enabling the module writes the user unit, and that the
        # package defaults to the system module's wrapped one (AGL-120, D4).
        homeModule =
          let
            evaluated = lib.evalModules {
              modules = [
                self.homeManagerModules.default
                ({ options, ... }: {
                  options.systemd.user.services = lib.mkOption {
                    type = lib.types.attrsOf lib.types.raw;
                    default = { };
                  };
                })
                { services.agl-daemon.enable = true; }
              ];
              specialArgs = {
                inherit pkgs;
                osConfig.programs.agl.wrappedPackage = pkgs.bash;
              };
            };
            unit = evaluated.config.systemd.user.services.agl-daemon;
            ok = unit.Service.ExecStart == "${pkgs.bash}/bin/agl daemon"
              && unit.Install.WantedBy == [ "default.target" ];
          in
          assert ok;
          pkgs.runCommand "${cargo.package.name}-home-module" { } "touch $out";
        clippy = agl.overrideAttrs (old: {
          pname = "${cargo.package.name}-clippy";
          nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
          buildPhase = ''
            runHook preBuild
            cargo clippy --offline --all-targets -- -D warnings
            runHook postBuild
          '';
          doCheck = false;
          installPhase = "touch $out";
        });
      };
    };
}
