{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { nixpkgs, ... }:
    let
      pkgs = nixpkgs.legacyPackages.x86_64-linux;

      # openvino-sys links libopenvino_c.so at build time, found through
      # OPENVINO_INSTALL_DIR/runtime/lib/intel64 (the layout of Intel's
      # archives); nixpkgs' openvino keeps its libraries in its lib output.
      # The linker wrapper puts this directory in the binary's runpath.
      # openvino-sys doesn't rerun when it changes: run
      # `cargo clean -p openvino-sys` after updating openvino.
      openvino-install = pkgs.linkFarm "openvino-install" {
        "runtime/lib/intel64" = "${pkgs.openvino.lib}/lib";
      };

      # RVM's ONNX export, and the split model the daemon runs: the network
      # without its full-resolution refiner step (see tools/split_refiner.py),
      # as OpenVINO IR. tools/convert_rvm.py puts back the AvgPool-1 layers
      # older OpenVINO made from it: the NPU runs the AvgPool-16 that newer
      # OpenVINO makes ~4x slower.
      rvm-onnx = pkgs.fetchurl {
        url = "https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp16.onnx";
        hash = "sha256-ag1c5swXcCYTvlSFWYebRSHtQkz+FN3EjRrKpE1hb2Q=";
      };
      rvm-model = pkgs.runCommand "rvm-mobilenetv3-fp16-core" {
        nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.onnx ps.openvino ps.numpy ])) ];
      } ''
        mkdir -p $out
        python ${./tools/split_refiner.py} ${rvm-onnx} core.onnx
        python ${./tools/convert_rvm.py} core.onnx $out/rvm_mobilenetv3_fp16_core.xml
      '';

      # MediaPipe's selfie segmenter (landscape, Apache-2.0), converted to
      # OpenVINO IR by tools/convert_selfie.py: OpenVINO can't read one of its
      # custom TFLite ops, and the conversion also makes it take the daemon's
      # f16 planes directly.
      selfie-tflite = pkgs.fetchurl {
        name = "selfie_segmenter_landscape.tflite";
        url = "https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/1/selfie_segmenter_landscape.tflite";
        hash = "sha256-SQ6epzQxPg3hD6DNnjxhM+NupNsrekm96e8Bn3J5a44=";
      };
      selfie-model = pkgs.runCommand "selfie-segmenter-landscape-openvino" {
        nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.openvino ])) ];
      } ''
        mkdir -p $out
        python ${./tools/convert_selfie.py} ${selfie-tflite} $out/selfie_segmenter_landscape.xml
      '';

      pythonEnv = pkgs.python3.withPackages (ps: with ps; [
        ps.openvino
        ps.onnx
      ]);

      video-effects-relay = pkgs.rustPlatform.buildRustPackage
        (finalAttrs: {
          pname = "video-effects-relay";
          version = "0.1.0";

          nativeBuildInputs = with pkgs; [
            pkg-config
            rustPlatform.bindgenHook
            makeWrapper
          ];

          buildInputs = with pkgs; [
            pipewire
            openvino
            vulkan-loader
            libjpeg_turbo
            # The GUI (gpui)
            fontconfig
            freetype
            libxkbcommon
            wayland
            libx11
            libxcb
          ];

          OPENVINO_INSTALL_DIR = openvino-install;

          src = ./.;
          cargoHash = "sha256-RRgkrWZlGEXKt877wfNFUJi73JyvQ07RVPErtbMFSUc=";
          cargoDepsName = finalAttrs.pname;

          # wgpu dlopens Vulkan, and the GUI (gpui) Wayland, so the linker
          # doesn't put them in the runpath. Added in postFixup, after the
          # runpath shrinking that would drop them again. The daemon also gets
          # the models, through variables that still override them.
          postFixup = ''
            patchelf --add-rpath ${pkgs.lib.makeLibraryPath [ pkgs.vulkan-loader pkgs.wayland ]} \
              $out/bin/video-effects-relay $out/bin/video-effects-relay-gui
            wrapProgram $out/bin/video-effects-relay \
              --set-default VIDEO_EFFECTS_RELAY_MODEL ${rvm-model}/rvm_mobilenetv3_fp16_core.xml \
              --set-default VIDEO_EFFECTS_RELAY_SELFIE_MODEL ${selfie-model}/selfie_segmenter_landscape.xml
          '';
        });
    in {
      packages.x86_64-linux.rvm-model = rvm-model;
      packages.x86_64-linux.selfie-model = selfie-model;
      packages.x86_64-linux.default = video-effects-relay;
      
      devShells.x86_64-linux.default = pkgs.mkShell {
        packages = with pkgs; [
          cargo
          rustc
          clippy
          rustfmt
          rust-analyzer
          pythonEnv
          vulkan-tools
          vulkan-validation-layers
          shaderc
        ];

        inputsFrom = [ video-effects-relay ];

        RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
        OPENVINO_INSTALL_DIR = openvino-install;
        VIDEO_EFFECTS_RELAY_MODEL = "${rvm-model}/rvm_mobilenetv3_fp16_core.xml";
        VIDEO_EFFECTS_RELAY_SELFIE_MODEL = "${selfie-model}/selfie_segmenter_landscape.xml";
        # The GUI (gpui) loads the Wayland and xkbcommon libraries at runtime,
        # like wgpu does Vulkan. OpenVINO finds Level Zero through its own
        # runpath, and the system NPU driver (hardware.cpu.intel.npu) finds its
        # compiler by store path.
        LD_LIBRARY_PATH = "/run/opengl-driver/lib:" + pkgs.lib.makeLibraryPath (with pkgs; [
          wayland
          libxkbcommon
          vulkan-loader
        ]);
        # prevents rebuilds from happening every single time I update the flake
        NIX_OUTPATH_USED_AS_RANDOM_SEED = "video-effects-relay";
      };
    };
}
