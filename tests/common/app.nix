{ pkgs }:
let
  python = pkgs.python3.withPackages (p: [ p.pygobject3 ]);
in
pkgs.stdenvNoCC.mkDerivation {
  name = "peck-test-app";
  dontUnpack = true;
  nativeBuildInputs = [ pkgs.gobject-introspection pkgs.wrapGAppsHook3 ];
  buildInputs = [ pkgs.gtk3 python ];
  installPhase = ''
    install -D ${./app.py} "$out/bin/peck-test-app"
  '';
}
