{ pkgs, peck }:
let
  common = import ./common { inherit pkgs peck; };
  config = pkgs.writeText "umbriel.toml" ''
    [general]
    autostart = ["peck daemon"]
    show_cheatsheet = false

    [appearance]
    prefer_no_csd = true

    [animation]
    enabled = false
  '';
in
pkgs.testers.runNixOSTest {
  name = "peck-umbriel";
  nodes.machine = {
    imports = [ common.machine ];
    virtualisation = {
      memorySize = 1024;
      cores = 2;
      qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    };
    programs.umbriel.enable = true;
    programs.bash.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ]; then
        export WLR_RENDERER_ALLOW_SOFTWARE=1
        exec umbriel -c ${config} > ~/compositor.log 2>&1
      fi
    '';
  };

  testScript = common.testScript "umbriel";
}
