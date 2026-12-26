{ pkgs }:
system:
# Keep the recipe alive without realising the proposed system during review.
pkgs.writeText "pikanix-candidate.json" (
  builtins.toJSON {
    schema = 1;
    derivation = builtins.unsafeDiscardOutputDependency system.drvPath;
    output = builtins.unsafeDiscardStringContext system.outPath;
  }
)
