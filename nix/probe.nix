{ stdenv }:
# Use only the sandbox shell's builtin. No input derivations, downloads
# or command text from the caller are needed to realise this recipe.
builtins.derivation {
  name = "pikanix-probe-v1";
  system = stdenv.hostPlatform.system;
  builder = "/bin/sh";
  args = [
    "-c"
    ''printf 'PikaNix build probe v1\n' > "$out"''
  ];
  allowSubstitutes = false;
  preferLocalBuild = true;
}
