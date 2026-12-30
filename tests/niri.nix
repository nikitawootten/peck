{ pkgs, peck }:
let
  common = import ./common { inherit pkgs peck; };
  config = pkgs.writeText "config.kdl" ''
    prefer-no-csd
    animations { off; }
    hotkey-overlay { skip-at-startup; }
    spawn-at-startup "peck" "daemon"
  '';
in
pkgs.testers.runNixOSTest {
  name = "peck-niri";
  nodes.machine = {
    imports = [ common.machine ];
    virtualisation = {
      memorySize = 1024;
      cores = 2;
      qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    };
    programs.niri.enable = true;
    programs.bash.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ]; then
        export WLR_RENDERER=pixman
        exec ${pkgs.cage}/bin/cage -- niri -c ${config} > ~/compositor.log 2>&1
      fi
    '';
  };

  testScript = common.testScript "niri";
}
