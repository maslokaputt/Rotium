{
  description = "Lightweight pixel-styled terminal music client powered by YouTube Music, yt-dlp, and mpv";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        runtimeDeps = with pkgs; [
          mpv
          yt-dlp
          ffmpeg
        ];
        buildDeps = with pkgs; [
          pkg-config
          openssl
        ];
      in
      {
        packages.default = pkgs.rustPlatform.buildRustPackage {
          pname = "rotium";
          version = "0.1.0";

          src = ./.;

          cargoLock = {
            lockFile = ./Cargo.lock;
          };

          nativeBuildInputs = [ pkgs.makeWrapper ] ++ buildDeps;
          buildInputs = buildDeps;

          postInstall = ''
            wrapProgram $out/bin/rotium \
              --prefix PATH : ${pkgs.lib.makeBinPath runtimeDeps}
          '';

          meta = with pkgs.lib; {
            description = "Lightweight pixel-styled terminal music client";
            homepage = "https://github.com/maslokaputt/Rotium";
            license = licenses.mit;
            mainProgram = "rotium";
          };
        };

        devShells.default = pkgs.mkShell {
          nativeBuildInputs = buildDeps;
          buildInputs = with pkgs; [
            cargo
            rustc
            rust-analyzer
            clippy
            rustfmt
          ] ++ buildDeps ++ runtimeDeps;

          RUST_SRC_PATH = "${pkgs.rust.packages.stable.rustPlatform.rustLibSrc}";
        };
      }
    );
}
