{
  pkgs,
  kioskPlayer ? null,
  kioskPatch ? null,
}:
assert kioskPatch == null || kioskPlayer != null; let
  src = ../..;
  version = "1.2.2";
  vendor = pkgs.rustPlatform.fetchCargoVendor {
    inherit src version;
    pname = "stremio-linux-shell-hdr";
    hash = "sha256-Xx2oIM9Ytlclury1wAULUbZFnJ6BC12nKU9I3HdeaEQ=";
  };
  gtk = pkgs.gtk4.overrideAttrs (old: {
    pname = "gtk4-stremio-hdr";
    postPatch =
      (old.postPatch or "")
      + ''
        ${pkgs.python3}/bin/python3 ${./patch-gtk.py}
      '';
  });
  outputSource = pkgs.writeText "htpc-hdr-output.py" (
    builtins.replaceStrings ["@kscreen-doctor@"]
    ["${pkgs.kdePackages.libkscreen}/bin/kscreen-doctor"]
    (builtins.readFile ./output.py)
  );
  output = pkgs.writeShellScript "htpc-hdr-output" ''
    exec ${pkgs.python3}/bin/python3 ${outputSource} "$@"
  '';
in
  (pkgs.stremio-linux-shell.override {
    gtk4 = gtk;
    wrapGAppsHook4 = pkgs.wrapGAppsHook4.override {gtk3 = gtk;};
  }).overrideAttrs (old: {
    inherit src version;
    meta =
      old.meta
      // {
        homepage = "https://github.com/Riezebos/stremio-linux-shell";
        changelog = "https://github.com/Riezebos/stremio-linux-shell/commits/main/";
      };
    buildInputs = old.buildInputs ++ [pkgs.libglvnd];
    cargoDeps = pkgs.runCommand "stremio-hdr-vendor" {} ''
      cp -r ${vendor} $out
      chmod -R u+w $out
      ${pkgs.python3}/bin/python3 ${./patch-libmpv.py} $out
    '';
    patches = pkgs.lib.optional (kioskPatch != null) kioskPatch;
    # Upstream 1.2.2 exposes build-time install directories; the older
    # nixpkgs out-path.patch is no longer applicable.
    preBuild =
      (old.preBuild or "")
      + ''
        export GETTEXT_DIR="$out/share/locale"
        export GSETTINGS_SCHEMA_DIR="$out/share/glib-2.0/schemas"
      '';
    postPatch =
      pkgs.lib.optionalString (kioskPatch != null) ''
        substituteInPlace src/app/imp.rs --replace-fail '@kiosk-player@' '${kioskPlayer}'
      ''
      + ''
        substituteInPlace data/com.stremio.Stremio.service \
          --replace-fail '/app/bin/stremio' "$out/bin/stremio"
        substituteInPlace src/app/video/imp.rs --replace-fail '@hdr-output@' '${output}'
        cp ${./launcher.sh} data/stremio.sh
        substituteInPlace data/stremio.sh \
          --replace-fail '@hdr-output@' '${output}' --subst-var out
      '';
    # WebKit and libadwaita retain their ABI-compatible stock builds. Resolve
    # their GTK dependency to the same private library, including subprocesses.
    preFixup =
      ''
        gappsWrapperArgs+=(--prefix LD_LIBRARY_PATH : "${gtk}/lib")
      ''
      + (old.preFixup or "");
    passthru =
      (old.passthru or {})
      // {
        hdrGtk = gtk;
        hdrOutput = output;
      };
  })
