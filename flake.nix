{
  description = "IrisPick flake: dev shell, packaged binary, and Home Manager systemd module";

  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixpkgs-unstable/nixexprs.tar.zst";
    fenix = {
      url = "https://flakehub.com/f/nix-community/fenix/0.1";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs:

    let
      supportedSystems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      forEachSupportedSystem =
        f:
        inputs.nixpkgs.lib.genAttrs supportedSystems (
          system:
          f {
            inherit system;
            pkgs = import inputs.nixpkgs {
              inherit system;
              overlays = [
                inputs.self.overlays.default
              ];
            };
          }
        );

      linuxRuntimeLibsFor =
        pkgs:
        pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
          pkgs.wayland
          pkgs.libxkbcommon
          pkgs.vulkan-loader
          pkgs.libGL
          pkgs.fontconfig.lib
          pkgs.pipewire
          pkgs.stdenv.cc.cc.lib
          (pkgs.libx11 or pkgs.xorg.libX11)
          (pkgs.libxcursor or pkgs.xorg.libXcursor)
          (pkgs.libxi or pkgs.xorg.libXi)
          (pkgs.libxrandr or pkgs.xorg.libXrandr)
        ];

      mkIrisPick =
        {
          pkgs,
          withOcrModels ? true,
        }:
        let
          isLinux = pkgs.stdenv.hostPlatform.isLinux;
          linuxRuntimeLibs = linuxRuntimeLibsFor pkgs;
          workspaceToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
          ocrLock = builtins.fromJSON (builtins.readFile ./crates/iris-ocr/models.lock.json);
          ocrDet = pkgs.fetchurl {
            inherit (ocrLock.files.det) url sha256;
          };
          ocrRec = pkgs.fetchurl {
            inherit (ocrLock.files."rec") url sha256;
          };
          rustPlatform = pkgs.makeRustPlatform {
            cargo = pkgs.rustToolchain;
            rustc = pkgs.rustToolchain;
          };
          checkFontConfig = pkgs.makeFontsConf {
            fontDirectories = [ pkgs.noto-fonts-cjk-sans ];
          };
        in
        rustPlatform.buildRustPackage {
          pname = "irispick";
          version = workspaceToml.workspace.package.version;

          src = pkgs.lib.cleanSource ./.;
          cargoLock.lockFile = ./Cargo.lock;

          cargoBuildFlags = [
            "-p"
            "irispick"
          ];
          cargoTestFlags = [
            "-p"
            "irispick"
            "-p"
            "iris-platform-linux"
            "-p"
            "iris-fonts"
            "-p"
            "iris-core"
            "-p"
            "iris-config"
          ];

          nativeBuildInputs = [
            pkgs.pkg-config
          ]
          ++ pkgs.lib.optionals isLinux [
            pkgs.rustPlatform.bindgenHook
            pkgs.patchelf
            pkgs.makeWrapper
          ];

          buildInputs = [
            pkgs.aws-lc
            pkgs.onnxruntime
          ]
          ++ linuxRuntimeLibs
          ++ pkgs.lib.optionals isLinux [
            pkgs.pipewire.dev
          ];

          nativeCheckInputs = pkgs.lib.optionals isLinux [
            pkgs.fontconfig
          ];

          env = {
            ORT_LIB_LOCATION = "${pkgs.onnxruntime}/lib";
            ORT_PREFER_DYNAMIC_LINK = "1";
          };

          preCheck = ''
            export HOME="$TMPDIR/home"
            export XDG_CACHE_HOME="$TMPDIR/cache"
            mkdir -p "$HOME" "$XDG_CACHE_HOME"
          ''
          + pkgs.lib.optionalString isLinux ''
            export FONTCONFIG_FILE="${checkFontConfig}"
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath (linuxRuntimeLibs ++ [ pkgs.onnxruntime ])}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
          '';

          postInstall =
            ''
              install -Dm644 -t "$out/share/licenses/irispick" \
                LICENSE CREDIT.md crates/iris-fonts/assets/LICENSE-tabler-icons.txt
            ''
            + pkgs.lib.optionalString withOcrModels ''
              ocrDir="$out/share/irispick/ocr/${ocrLock.id}"
              install -Dm644 "${ocrDet}" "$ocrDir/${ocrLock.files.det.file}"
              install -Dm644 "${ocrRec}" "$ocrDir/${ocrLock.files."rec".file}"
              install -Dm644 "${ocrLock.files.dict.source}" "$ocrDir/${ocrLock.files.dict.file}"
              if [ -f "crates/iris-ocr/assets/PaddleOCR-LICENSE.txt" ]; then
                install -Dm644 "crates/iris-ocr/assets/PaddleOCR-LICENSE.txt" "$ocrDir/PaddleOCR-LICENSE.txt"
              fi
            ''
            + pkgs.lib.optionalString isLinux ''
              install -Dm644 \
                "crates/iris-platform-linux/assets/io.github.irispick.IrisPick.desktop" \
                "$out/share/applications/io.github.irispick.IrisPick.desktop"
              for size in 16 24 32 48 64 128 256 512; do
                install -Dm644 \
                  "crates/iris-platform-linux/assets/icons/hicolor/''${size}x''${size}/apps/io.github.irispick.IrisPick.png" \
                  "$out/share/icons/hicolor/''${size}x''${size}/apps/io.github.irispick.IrisPick.png"
              done
              install -Dm644 \
                "crates/iris-platform-linux/assets/icons/hicolor/256x256/apps/io.github.irispick.IrisPick.png" \
                "$out/share/pixmaps/io.github.irispick.IrisPick.png"
              install -Dm644 \
                "crates/iris-platform-linux/assets/irispick.service" \
                "$out/lib/systemd/user/irispick.service"
              substituteInPlace "$out/lib/systemd/user/irispick.service" \
                --replace-fail "/usr/bin/irispick" "$out/bin/irispick"
            '';

          postFixup = pkgs.lib.optionalString isLinux ''
            patchelf --add-rpath "${pkgs.lib.makeLibraryPath (linuxRuntimeLibs ++ [ pkgs.onnxruntime ])}" \
              "$out/bin/irispick"
            wrapProgram "$out/bin/irispick" --prefix PATH : "${pkgs.lib.makeBinPath [ pkgs.zenity ]}"
          '';

          meta = with pkgs.lib; {
            description = "HDR screenshot, annotation, OCR and floating pin tool";
            license = [ licenses.mit ] ++ optional withOcrModels licenses.asl20;
            mainProgram = "irispick";
            platforms = platforms.linux ++ platforms.darwin;
          };
        };

      irispickHomeManagerModule =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.services.irispick;
        in
        {
          options.services.irispick = {
            enable = lib.mkEnableOption "IrisPick Linux screenshot, annotation, OCR and pin daemon";

            package = lib.mkOption {
              type = lib.types.package;
              default = inputs.self.packages.${pkgs.stdenv.hostPlatform.system}.irispick;
              defaultText = lib.literalExpression "inputs.irispick.packages.\${pkgs.stdenv.hostPlatform.system}.irispick";
              description = "The IrisPick package to install and run.";
            };

            systemdTarget = lib.mkOption {
              type = lib.types.str;
              default = (config.wayland or { }).systemd.target or "graphical-session.target";
              defaultText = lib.literalExpression ''config.wayland.systemd.target or "graphical-session.target"'';
              description = "Systemd user target that starts and stops the IrisPick daemon.";
            };

            extraArgs = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
              description = "Extra command-line arguments passed to irispick.";
            };

            environment = lib.mkOption {
              type = lib.types.attrsOf lib.types.str;
              default = { };
              example = {
                IRISPICK_LINUX_CAPTURE = "ext";
              };
              description = "Environment variables passed to the IrisPick user service.";
            };
          };

          config = lib.mkIf cfg.enable {
            home.packages = [ cfg.package ];

            systemd.user.services.irispick = {
              Unit = {
                Description = "IrisPick Linux screenshot, annotation, OCR and pin daemon";
                PartOf = [ cfg.systemdTarget ];
                After = [ cfg.systemdTarget ];
                ConditionEnvironment = [ "|WAYLAND_DISPLAY" "|DISPLAY" ];
              };

              Service = {
                Type = "simple";
                UnsetEnvironment = "WAYLAND_SOCKET";
                ExecStart = lib.escapeShellArgs (
                  [
                    "${cfg.package}/bin/irispick"
                    "--daemon"
                  ]
                  ++ cfg.extraArgs
                );
                Restart = "on-failure";
                RestartSec = 2;
              }
              // lib.optionalAttrs (cfg.environment != { }) {
                Environment = lib.mapAttrsToList (name: value: "${name}=${value}") cfg.environment;
              };

              Install = {
                WantedBy = [ cfg.systemdTarget ];
              };
            };
          };
        };
    in
    {
      overlays.default = final: prev: {
        rustToolchain =
          with inputs.fenix.packages.${prev.stdenv.hostPlatform.system};
          combine (
            with stable;
            [
              clippy
              rustc
              cargo
              rustfmt
              rust-src
            ]
          );

        irispick = mkIrisPick { pkgs = final; };
      };

      packages = forEachSupportedSystem (
        { pkgs, ... }:
        {
          irispick = pkgs.irispick;
          default = pkgs.irispick;
        }
      );

      homeManagerModules = {
        irispick = irispickHomeManagerModule;
        default = irispickHomeManagerModule;
      };

      devShells = forEachSupportedSystem (
        { pkgs, system }:
        let
          isLinux = pkgs.stdenv.hostPlatform.isLinux;
          linuxRuntimeLibs = linuxRuntimeLibsFor pkgs;
        in
        {
          default = pkgs.mkShell {
            packages =
              with pkgs;
              [
                rustToolchain
                openssl
                pkg-config
                python3
                cargo-deny
                cargo-edit
                cargo-watch
                rust-analyzer
                inputs.self.formatter.${system}
              ]
              ++ pkgs.lib.optionals isLinux [
                wayland
                zenity
                libxkbcommon
                vulkan-loader
                fontconfig
                noto-fonts-cjk-sans
                pipewire.dev
                rustPlatform.bindgenHook
              ];

            env = {
              # Required by rust-analyzer
              RUST_SRC_PATH = "${pkgs.rustToolchain}/lib/rustlib/src/rust/library";
            }
            // pkgs.lib.optionalAttrs isLinux {
              LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath linuxRuntimeLibs;
            };
          };
        }
      );

      formatter = forEachSupportedSystem ({ pkgs, ... }: pkgs.nixfmt-tree);
    };
}
