{
  description = "Stremio embedded HDR10 for NVIDIA / KWin on NixOS";
  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-26.05";
  outputs = {nixpkgs, ...}: let
    system = "x86_64-linux";
    pkgs = import nixpkgs {
      inherit system;
      config.allowUnfree = true;
    };
  in {
    packages.${system}.default = import ./nix/hdr {inherit pkgs;};
  };
}
