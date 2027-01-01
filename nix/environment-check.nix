{ pkgs, environment }:
let
  jq = pkgs.lib.getBin pkgs.jq;
  ripgrep = pkgs.lib.getBin pkgs.ripgrep;
  yq = pkgs.lib.getBin pkgs.yq-go;
  invalidScope = environment {
    inherit pkgs;
    directory = ./.;
    scope = "all";
  };
in
assert !(builtins.tryEval (builtins.length invalidScope)).success;
# Generate fixtures inside the build, never using import-from-derivation.
# The nested evaluator needs only the consumer file and the fixed pins.
pkgs.runCommand "pikanix-environment-check" { nativeBuildInputs = [ pkgs.nix ]; } ''
  test -x ${jq}/bin/jq
  test -x ${ripgrep}/bin/rg
  test -x ${yq}/bin/yq
  mkdir valid
  file=pikanix.project.jq.json
  record='{"output":"${jq}","schema":1,"scope":"project","tool":"jq"}'
  printf '%s\n' "$record" > "valid/$file"
  printf '%s\n' '{"output":"${ripgrep}","schema":1,"scope":"project","tool":"ripgrep"}' \
    > valid/pikanix.project.ripgrep.json
  printf '%s\n' '{"output":"${yq}","schema":1,"scope":"project","tool":"yq-go"}' \
    > valid/pikanix.project.yq-go.json
  sed 's/project/user/' "valid/$file" > valid/pikanix.user.jq.json
  sed 's/project/system/' valid/pikanix.project.ripgrep.json > valid/pikanix.system.ripgrep.json
  sed 's/project/user/' valid/pikanix.project.yq-go.json > valid/pikanix.user.yq-go.json
  sed 's/project/system/' valid/pikanix.project.yq-go.json > valid/pikanix.system.yq-go.json
  echo invalid > valid/pikanix.project.other.json
  echo 'throw "unexpected import"' > valid/default.nix

  mkdir version scope tool pin extra duplicate whitespace newline link dangling nested mixed
  mkdir yq-invalid yq-old yq-link yq-extra onlyjq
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
  echo invalid > yq-invalid/pikanix.project.yq-go.json
  sed 's|${yq}|${jq}|' valid/pikanix.project.yq-go.json > yq-old/pikanix.project.yq-go.json
  ln -s "../valid/pikanix.project.yq-go.json" yq-link/pikanix.project.yq-go.json
  sed 's/}$/,"extra":1}/' valid/pikanix.project.yq-go.json > yq-extra/pikanix.project.yq-go.json
  cp "valid/$file" onlyjq/pikanix.project.jq.json

  cat > check.nix <<'EOF'
  let
    environment = import ${./environment.nix};
    pkgs = {
      lib.getBin = package: package.bin or package;
      jq = { tool = "jq-dev"; bin = { tool = "jq"; outPath = "${jq}"; }; };
      ripgrep = { tool = "ripgrep"; outPath = "${ripgrep}"; };
      yq-go = { tool = "yq-go-dev"; bin = { tool = "yq-go"; outPath = "${yq}"; }; };
    };
    names = directory: scope:
      map (package: package.tool) (environment { inherit pkgs directory scope; });
    explicitFalse = directory: scope:
      map (package: package.tool) (environment { inherit pkgs directory scope; includeYqGo = false; });
    withYq = directory: scope:
      map (package: package.tool) (environment { inherit pkgs directory scope; includeYqGo = true; });
    rejected = dir: !(builtins.tryEval (builtins.length (names dir "project"))).success;
    rejectedYq = dir: !(builtins.tryEval (builtins.length (withYq dir "project"))).success;
    ignoredYq = dir: names dir "project" == [ ] && explicitFalse dir "project" == [ ];
  in
  assert names ./missing "project" == [ ];
  assert withYq ./missing "project" == [ ];
  assert names ./valid "project" == [ "jq" "ripgrep" ];
  assert explicitFalse ./valid "project" == [ "jq" "ripgrep" ];
  assert names ./valid "user" == [ "jq" ];
  assert explicitFalse ./valid "user" == [ "jq" ];
  assert names ./valid "system" == [ "ripgrep" ];
  assert explicitFalse ./valid "system" == [ "ripgrep" ];
  assert withYq ./valid "project" == [ "jq" "ripgrep" "yq-go" ];
  assert withYq ./valid "user" == [ "jq" "yq-go" ];
  assert withYq ./valid "system" == [ "ripgrep" "yq-go" ];
  # With yq-go enabled, a missing yq-go declaration is skipped without hiding jq.
  assert withYq ./onlyjq "project" == [ "jq" ];
  assert names ./onlyjq "project" == [ "jq" ];
  assert names ./mixed "user" == [ ];
  assert withYq ./mixed "user" == [ ];
  assert builtins.all rejected [
    ./version ./scope ./tool ./pin ./extra ./duplicate ./whitespace
    ./newline ./link ./dangling ./nested ./mixed
  ];
  # Invalid, expired, linked or extended yq-go records are ignored unless the
  # caller explicitly selects yq-go, then rejected byte-for-byte.
  assert builtins.all ignoredYq [ ./yq-invalid ./yq-old ./yq-link ./yq-extra ];
  assert builtins.all rejectedYq [ ./yq-invalid ./yq-old ./yq-link ./yq-extra ./mixed ];
  true
  EOF
  nix-instantiate --store dummy:// --eval --strict check.nix > "$out"
  grep -Fx true "$out"
''
