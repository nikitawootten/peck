{ pkgs, peck }:
let
  username = "alice";
  app = import ./app.nix { inherit pkgs; };
in
{
  machine = {
    programs.dconf.profiles.user.databases = [
      { settings."org/gnome/desktop/interface".toolkit-accessibility = true; }
    ];
    services.gnome.at-spi2-core.enable = true;
    environment.systemPackages = [ peck app ];
    users.users.${username}.isNormalUser = true;
    services.getty.autologinUser = username;
  };

  testScript = compositor: builtins.readFile ./test.py + ''
    run_test("${compositor}", "${username}")
  '';
}
