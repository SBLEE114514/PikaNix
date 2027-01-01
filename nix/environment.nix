{
  pkgs,
  directory,
  scope,
  includeYqGo ? false,
}:
let
  # Do not interpolate a path literal into a string or derivation. Only read
  # the fixed names for this scope, without importing the directory.
  dir = toString directory;
  entries = builtins.readDir dir;
  # Old callers keep the original jq and ripgrep order without evaluating the
  # yq-go package. New declarations are selected only when explicitly enabled.
  tools = [
    "jq"
    "ripgrep"
  ]
  ++ (if includeYqGo then [ "yq-go" ] else [ ]);
  select =
    tool:
    let
      name = "pikanix.${scope}.${tool}.json";
      # mkShell can select the dev output of a multi-output derivation.
      # Use the same executable output as the trial for every scope.
      package = pkgs.lib.getBin pkgs.${tool};
      expected = builtins.toJSON {
        schema = 1;
        inherit scope tool;
        output = package.outPath;
      };
    in
    if !(entries ? ${name}) then
      [ ]
    else if entries.${name} != "regular" then
      throw "PikaNix requires a regular file for ${name}"
    # Match the entire canonical record, including duplicate keys and whitespace.
    else if builtins.readFile (dir + "/" + name) != expected + "\n" then
      throw "Invalid or outdated ${name}. Review the selected scope and retry with this package set."
    else
      [ package ];
in
if
  !(builtins.elem scope [
    "project"
    "user"
    "system"
  ])
then
  throw "PikaNix scope must be project, user or system"
else if !(builtins.pathExists dir) then
  [ ]
else if builtins.readFileType dir != "directory" then
  throw "PikaNix requires a declaration directory"
else
  builtins.concatMap select tools
