{ pkgs, environment }:
let
  jq = pkgs.lib.getBin pkgs.jq;
  ripgrep = pkgs.lib.getBin pkgs.ripgrep;
  invalidScope = environment {
    inherit pkgs;
    directory = ./.;
    scope = "all";
  };
in
assert !(builtins.tryEval (builtins.length invalidScope)).success;
# Generate fixtures inside the build, never using import-from-derivation.
# The nested evaluator needs only the consumer file and the two actual pins.
pkgs.runCommand "pikanix-environment-check" { nativeBuildInputs = [ pkgs.nix ]; } ''
  test -x ${jq}/bin/jq
  test -x ${ripgrep}/bin/rg
  mkdir valid
  file=pikanix.project.jq.json
  record='{"output":"${jq}","schema":1,"scope":"project","tool":"jq"}'
  printf '%s\n' "$record" > "valid/$file"
  printf '%s\n' '{"output":"${ripgrep}","schema":1,"scope":"project","tool":"ripgrep"}' \
    > valid/pikanix.project.ripgrep.json
  sed 's/project/user/' "valid/$file" > valid/pikanix.user.jq.json
  sed 's/project/system/' valid/pikanix.project.ripgrep.json > valid/pikanix.system.ripgrep.json
  echo invalid > valid/pikanix.project.other.json
  echo 'throw "unexpected import"' > valid/default.nix

  mkdir version scope tool pin extra duplicate whitespace newline link dangling nested mixed
  sed 's/"schema":1/"schema":2/' "valid/$file" > "version/$file"
  cp valid/pikanix.user.jq.json "scope/$file"
  sed 's/"jq"/"ripgrep"/' "valid/$file" > "tool/$file"
  sed 's|${jq}|${ripgrep}|' "valid/$file" > "pin/$file"
  sed 's/}$/,"extra":1}/' "valid/$file" > "extra/$file"
  sed 's/}$/,"schema":1}/' "valid/$file" > "duplicate/$file"
  printf ' %s\n' "$record" > "whitespace/$file"
  printf '%s' "$record" > "newline/$file"
  ln -s "../valid/$file" "link/$file"
  ln -s missing "dangling/$file"
  mkdir "nested/$file"
  cp "valid/$file" "mixed/$file"
  echo invalid > mixed/pikanix.project.ripgrep.json

  cat > check.nix <<'EOF'
  let
    environment = import ${./environment.nix};
    pkgs = {
      lib.getBin = package: package.bin or package;
      jq = { tool = "jq-dev"; bin = { tool = "jq"; outPath = "${jq}"; }; };
      ripgrep = { tool = "ripgrep"; outPath = "${ripgrep}"; };
    };
    names = directory: scope:
      map (package: package.tool) (environment { inherit pkgs directory scope; });
    rejected = dir: !(builtins.tryEval (builtins.length (names dir "project"))).success;
  in
  assert names ./missing "project" == [ ];
  assert names ./valid "project" == [ "jq" "ripgrep" ];
  assert names ./valid "user" == [ "jq" ];
  assert names ./valid "system" == [ "ripgrep" ];
  assert names ./mixed "user" == [ ];
  assert builtins.all rejected [
    ./version ./scope ./tool ./pin ./extra ./duplicate ./whitespace
    ./newline ./link ./dangling ./nested ./mixed
  ];
  true
  EOF
  nix-instantiate --store dummy:// --eval --strict check.nix > "$out"
  grep -Fx true "$out"
''
