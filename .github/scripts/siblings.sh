#!/usr/bin/env bash
# Put the source trees this workspace builds against beside the checkout,
# where its Cargo.toml files look for them.
#
# The editor is built on alterion-open-app-shell (which also holds the
# assistant bridge every package ships) and patches alterion-mpp-parser from
# a local copy. Both are path dependencies that point OUT of this repository,
# at ../alterion-open-app-shell and ../crates/alterion-mpp-parser, so a
# checkout of this repository alone does not build. On a developer machine
# they are already there; on a runner they are cloned here.
#
# Only what the manifests actually reference is fetched, so a commit from
# before the shell existed builds without any of this configured.
#
# Where each comes from is a repository variable, not a hard coded URL, so
# moving a repository is a settings change rather than a commit:
#
#   ALTERION_SHELL_REPO        git URL of alterion-open-app-shell
#   ALTERION_MPP_PARSER_REPO   git URL of alterion-mpp-parser
#   ALTERION_SHELL_REF         branch or tag of the shell (default: its HEAD)
#   ALTERION_MPP_PARSER_REF    branch or tag of the parser (default: its HEAD)
#   SIBLINGS_TOKEN             (secret) read token, only if either is private
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
parent="$(dirname "$root")"

# Every manifest in the workspace, read once. A path that leaves the repository
# is what makes a sibling necessary.
manifests="$(find "$root" -name Cargo.toml -not -path '*/target/*' -print0 | xargs -0 cat)"

# A here-string, not a pipe: under pipefail, grep -q quitting at the first
# match would fail the writer with SIGPIPE and read as "not needed".
needs() { grep -q "path *= *\"[./]*$1" <<<"$manifests"; }

fetch() {
  local what="$1" url="$2" ref="$3" dest="$4"
  if [ -f "$dest/Cargo.toml" ]; then
    echo "$what already at $dest"
    return
  fi
  if [ -z "$url" ]; then
    echo "::error::this commit builds against $what at $dest, and no repository variable says where to clone it from. Set it under Settings > Secrets and variables > Actions > Variables."
    exit 1
  fi
  local args=(clone --depth 1)
  [ -n "$ref" ] && args+=(--branch "$ref")
  mkdir -p "$(dirname "$dest")"
  if [ -n "${SIBLINGS_TOKEN:-}" ]; then
    # Through a credential helper rather than in the URL, so the token is
    # never part of a command line, a remote's config or the log.
    # shellcheck disable=SC2016
    git -c credential.helper='!f() { echo username=oauth2; echo "password=$SIBLINGS_TOKEN"; }; f' \
      "${args[@]}" "$url" "$dest"
  else
    git "${args[@]}" "$url" "$dest"
  fi
  echo "$what $(git -C "$dest" rev-parse --short HEAD) at $dest"
}

if needs 'alterion-open-app-shell/'; then
  fetch alterion-open-app-shell "${ALTERION_SHELL_REPO:-}" "${ALTERION_SHELL_REF:-}" \
    "$parent/alterion-open-app-shell"
fi
if needs 'crates/alterion-mpp-parser'; then
  fetch alterion-mpp-parser "${ALTERION_MPP_PARSER_REPO:-}" "${ALTERION_MPP_PARSER_REF:-}" \
    "$parent/crates/alterion-mpp-parser"
fi
