#!/usr/bin/env bash
# Cut a release: build what this machine can build, then publish it.
#
#   packaging/release.sh --build            build artefacts only
#   packaging/release.sh --tag              create and push the git tag
#   packaging/release.sh --publish          upload to GitLab and GitHub
#   packaging/release.sh --all              all three, in that order
#   packaging/release.sh --mirror           copy the GitHub release to GitLab
#   packaging/release.sh --manifest         re-read the release and republish
#                                           SHA256SUMS and `latest`
#
# The usual route is GitHub Actions, not this machine:
#
#   1. packaging/release.sh --tag     the tag push starts release.yml, which
#                                     builds Linux, Windows and macOS, writes
#                                     and signs SHA256SUMS, and leaves it all
#                                     on a DRAFT release
#   2. publish the draft on GitHub    as latest, not as a prerelease
#   3. packaging/release.sh --mirror  GitLab is where the updater asks first,
#                                     so nothing updates until this has run
#
# --all is the route without Actions: everything is built here, so the .dmg
# only comes along when this runs on a Mac. Use one route or the other for a
# given version, not both: each writes its own SHA256SUMS.
#
# --manifest is for a release whose files changed after it was published. It
# rebuilds SHA256SUMS from what is actually attached; a signature beside the
# old checksums is removed rather than left vouching for a file that changed.
#
# Tokens come from the environment and are never read from or written to a
# file, so nothing here can leave a credential behind in the checkout:
#
#   GITLAB_TOKEN   needs api scope (Release: Create, Package: Create)
#   GITHUB_TOKEN   needs repo scope, or use an already authenticated `gh`
#
# Set them for one command rather than exporting them into your shell history:
#
#   GITLAB_TOKEN=... GITHUB_TOKEN=... packaging/release.sh --all
#
# The version is read from the workspace Cargo.toml. There is no flag to
# override it: two sources of truth for a version number is how a release ends
# up labelled one thing and containing another.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
dist="$root/target/release-artifacts"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
tag="v$version"

# The shared app shell the editor is built on, and where the assistant bridge
# lives. Cargo.toml finds it beside this repository; when it is not there it
# is cloned there from shell_git_url.
# TODO: set shell_git_url once alterion-open-app-shell has a remote. Until
# then a release needs a checkout of the shell beside this one.
shell_git_url=""
shell="${ALTERION_SHELL_DIR:-$root/../alterion-open-app-shell}"

gitlab_project="alterion-software%2Falterion-open-project"
github_repo="Alterion-Software/Alterion-Open-Project"

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$1" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }

# Hash everything in a directory except the files that describe it. `*`
# is expanded before the redirection truncates SHA256SUMS, so hashing `*`
# blind would list a zero-length SHA256SUMS as though it were an artefact.
# SHA256SUMS.asc is the signature release.yml puts beside it, and describes
# the manifest rather than being an artefact.
checksum_dir() {
  local dir="$1"
  ( cd "$dir" && rm -f SHA256SUMS && \
    find . -maxdepth 1 -type f ! -name SHA256SUMS ! -name SHA256SUMS.asc ! -name latest -printf '%P\n' \
    | sort | xargs -r sha256sum -- > SHA256SUMS )
}

do_build=0 do_tag=0 do_publish=0 do_manifest=0 do_mirror=0
for arg in "$@"; do
  case "$arg" in
    --build)   do_build=1 ;;
    --tag)     do_tag=1 ;;
    --publish) do_publish=1 ;;
    --all)     do_build=1; do_tag=1; do_publish=1 ;;
    --manifest) do_manifest=1 ;;
    --mirror)  do_mirror=1 ;;
    -h|--help) sed -n '2,38p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)         die "unknown option: $arg" ;;
  esac
done
[ $((do_build + do_tag + do_publish + do_manifest + do_mirror)) -gt 0 ] || die "nothing to do; try --all or --help"

# ---------------------------------------------------------------- build

if [ "$do_build" = 1 ]; then
  step "Checking the tree is releasable"
  # A release built from a dirty tree cannot be reproduced from its tag, and
  # the tag is the only thing anyone downloading it will have.
  [ -z "$(git -C "$root" status --porcelain)" ] || die "uncommitted changes; commit them first"

  if [ ! -f "$shell/Cargo.toml" ]; then
    [ -n "$shell_git_url" ] || die "alterion-open-app-shell not found at $shell and shell_git_url is not set"
    step "Fetching the app shell"
    git clone --depth 1 "$shell_git_url" "$shell"
  fi

  cargo test --workspace --manifest-path "$root/Cargo.toml"
  cargo clippy --workspace --all-targets --manifest-path "$root/Cargo.toml" -- -D warnings

  mkdir -p "$dist"

  step "Linux packages"
  # The editor, the launcher the menu entry starts and the AI assistant
  # bridge, in the tarball the updater and install.sh fetch, plus a .deb,
  # .rpm and AppImage when nfpm and appimagetool are installed. The same
  # script release.yml runs, so a release cut here and one cut by Actions
  # carry the same tarball.
  ALTERION_SHELL_DIR="$shell" "$root/packaging/linux/package.sh" --out "$dist"

  step "Windows installer"
  # Cross-builds from Linux, so it runs here. It needs the mingw toolchain and
  # the msvc target; if either is missing, say so rather than shipping a
  # release that quietly has no Windows download.
  if "$root/packaging/windows/build-installer.sh"; then
    # By name, not by glob: that directory keeps every installer ever built,
    # and publishing a stale one beside the real one is worse than publishing
    # none at all.
    setup="$(ls "$root/packaging/windows/dist"/*"$version"-setup.exe 2>/dev/null | head -1)"
    if [ -n "$setup" ]; then
      cp "$setup" "$dist/"
      echo "  $(basename "$setup")"
    else
      warn "the installer built but no file matching $version was found"
    fi
  else
    warn "Windows installer failed; the release will have no Windows download"
  fi

  step "macOS disk image"
  # Apple's SDK cannot be redistributed, so this is the one artefact that has
  # to be built on a Mac. On Linux it is skipped, not failed.
  if [ "$(uname -s)" = "Darwin" ]; then
    "$root/packaging/macos/build-dmg.sh"
    cp "$root/packaging/macos/dist"/*.dmg "$dist/"
  else
    warn "not on macOS, skipping the .dmg; build it there with packaging/macos/build-dmg.sh and add it to the release"
  fi

  step "Checksums and the version marker"
  # `latest` is the only file a running app fetches on a routine check, so it
  # holds the version and nothing else. SHA256SUMS is the manifest: which
  # platforms have a build, what each is called, and what it must hash to.
  # A platform with no line here has no update, which is the truthful answer
  # and better than an app guessing a filename and finding a 404.
  printf '%s\n' "$version" > "$dist/latest"
  checksum_dir "$dist"
  cat "$dist/SHA256SUMS"
fi

# ---------------------------------------------------------------- tag

if [ "$do_tag" = 1 ]; then
  step "Tagging $tag"
  if git -C "$root" rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    warn "$tag already exists locally, leaving it alone"
  else
    # An annotated tag carries a message and an author; a lightweight one is
    # just a moving pointer, which is not what a release should hang off.
    git -C "$root" tag -a "$tag" -m "Alterion Open Project $version"
  fi
  git -C "$root" push origin "$tag"
fi

# The two descriptor files also go to a FIXED slot, under the literal version
# "latest". That slot is the only address a running app has to know, and it is
# deliberately not a release permalink:
#
#   GitHub's /releases/latest/ skips anything marked prerelease, so it is
#   only usable while every release is marked latest, which is one checkbox
#   away from breaking. GitLab's release permalink needs direct asset links
#   with a filepath, which the generic package registry does not produce.
#
# The generic registry accepts any string as a version, so "latest" is a
# perfectly good permanent address that no release semantics can move.
publish_descriptors_to_fixed_slot() {
  local dir="$1"
  [ -n "${GITLAB_TOKEN:-}" ] || { warn "GITLAB_TOKEN not set, the fixed 'latest' slot was not updated"; return; }
  local api="https://gitlab.com/api/v4/projects/$gitlab_project"
  local f
  for f in latest SHA256SUMS; do
    curl --fail --silent --show-error \
         --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
         --upload-file "$dir/$f" \
         "$api/packages/generic/alterion-open-project/latest/$f" >/dev/null
    echo "  fixed slot updated: $f"
  done
}

# ---------------------------------------------------------------- publish

# The release notes are the section of the changelog for this version, so the
# two can never drift apart.
notes_for() {
  awk -v want="## $version" '
    $0 == want { on = 1; next }
    on && /^## / { exit }
    on { print }
  ' "$root/CHANGELOG.md"
}

# Upload every file in a directory to GitLab's generic package registry and
# create the GitLab release linking to them. Shared by --publish, which hands
# it what was built here, and --mirror, which hands it what Actions built.
publish_gitlab() {
  local dir="$1" notes="$2"
  step "GitLab"
  if [ -n "${GITLAB_TOKEN:-}" ]; then
    local api="https://gitlab.com/api/v4/projects/$gitlab_project"
    local links=() f base assets
    for f in "$dir"/*; do
      base="$(basename "$f")"
      # The generic package registry is what a release asset links to; the
      # release itself only holds links, never bytes.
      curl --fail --silent --show-error \
           --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
           --upload-file "$f" \
           "$api/packages/generic/alterion-open-project/$version/$base" >/dev/null
      links+=("{\"name\":\"$base\",\"url\":\"$api/packages/generic/alterion-open-project/$version/$base\"}")
      echo "  uploaded $base"
    done
    assets="$(IFS=,; echo "${links[*]}")"
    jq -n --arg tag "$tag" --arg name "Alterion Open Project $version" \
          --arg desc "$notes" --argjson links "[$assets]" \
          '{tag_name:$tag, name:$name, description:$desc, assets:{links:$links}}' \
    | curl --fail --silent --show-error \
           --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
           --header "Content-Type: application/json" \
           --data @- "$api/releases" >/dev/null
    echo "  release created"
    publish_descriptors_to_fixed_slot "$dir"
  else
    warn "GITLAB_TOKEN not set, skipping GitLab"
  fi
}

if [ "$do_publish" = 1 ]; then
  [ -d "$dist" ] || die "no artefacts in $dist; run --build first"
  notes="$(notes_for)"
  [ -n "$notes" ] || die "no '## $version' section in CHANGELOG.md"

  # The tag push from --tag also starts release.yml. It takes the best part of
  # an hour, so in --all this normally gets there first, and release.yml then
  # leaves a published release alone. If its draft is already there, this is
  # the wrong route for this version: two sets of builds with two SHA256SUMS
  # is how a checksum stops matching its file. Asked before anything is
  # uploaded anywhere, so GitLab is not left with half a release.
  if command -v gh >/dev/null && gh release view "$tag" --repo "$github_repo" >/dev/null 2>&1; then
    die "GitHub already has a release for $tag (release.yml's draft?). Publish that draft and run --mirror instead"
  fi

  publish_gitlab "$dist" "$notes"

  step "GitHub"
  if command -v gh >/dev/null && { [ -n "${GITHUB_TOKEN:-}" ] || gh auth status >/dev/null 2>&1; }; then
    # Published as the latest release, not a prerelease, even though the
    # version carries a -beta suffix. Marking it prerelease hides it from
    # GitHub's /releases/latest/ and from the repository header, which is the
    # opposite of what a beta you want people to install should do.
    gh release create "$tag" "$dist"/* \
       --repo "$github_repo" \
       --title "Alterion Open Project $version" \
       --notes "$notes" \
       --latest
    echo "  release created"
  else
    warn "no authenticated gh and no GITHUB_TOKEN, skipping GitHub"
  fi
fi

# ---------------------------------------------------------------- manifest

# Re-read what is actually attached to the release and republish the two files
# that describe it. For a release whose files changed after it was published,
# such as a .dmg attached by hand: the SHA256SUMS written when it was made
# cannot include a file that arrived later.
#
# The hashes are computed from the downloaded files, never copied from
# anywhere. A checksum that was not derived from the bytes it describes is
# decoration.
if [ "$do_manifest" = 1 ]; then
  command -v gh >/dev/null || die "the manifest is rebuilt from the GitHub release; gh is needed"
  work="$(mktemp -d)"
  trap 'rm -rf "${work:-}" "${mirror:-}"' EXIT

  step "Reading what is attached to $tag"
  gh release download "$tag" --repo "$github_repo" --dir "$work" \
     --pattern '*' --clobber
  # The old descriptors are inputs to nothing; drop them before rehashing,
  # keeping the old manifest aside to see whether anything changed.
  old_sums=""
  [ -f "$work/SHA256SUMS" ] && old_sums="$(cat "$work/SHA256SUMS")"
  had_signature=0
  [ -f "$work/SHA256SUMS.asc" ] && had_signature=1
  rm -f "$work/SHA256SUMS" "$work/SHA256SUMS.asc" "$work/latest"
  ls -1 "$work" | sed 's/^/  /'
  [ -n "$(ls -A "$work")" ] || die "no artefacts on that release"

  step "Rebuilding SHA256SUMS and latest"
  printf '%s\n' "$version" > "$work/latest"
  checksum_dir "$work"
  cat "$work/SHA256SUMS"

  step "Republishing"
  if [ "$(cat "$work/SHA256SUMS")" = "$old_sums" ]; then
    echo "  SHA256SUMS on GitHub already says this; left as it is, with its signature"
  else
    gh release upload "$tag" "$work/SHA256SUMS" "$work/latest" \
       --repo "$github_repo" --clobber
    echo "  GitHub updated"
    if [ "$had_signature" = 1 ]; then
      # The signature was made over the old checksums and the release key is
      # not on this machine, so it can only be removed, not renewed. Rerun
      # release.yml for this tag to get a signed one back.
      gh release delete-asset "$tag" SHA256SUMS.asc --repo "$github_repo" --yes
      warn "SHA256SUMS.asc no longer matched and was removed; rerun release.yml to sign again"
    fi
  fi

  if [ -n "${GITLAB_TOKEN:-}" ]; then
    api="https://gitlab.com/api/v4/projects/$gitlab_project"
    for f in SHA256SUMS latest; do
      curl --fail --silent --show-error \
           --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
           --upload-file "$work/$f" \
           "$api/packages/generic/alterion-open-project/$version/$f" >/dev/null
      echo "  GitLab updated: $f"
    done
    publish_descriptors_to_fixed_slot "$work"
  else
    warn "GITLAB_TOKEN not set, GitLab still has the old checksums"
  fi
fi

# ---------------------------------------------------------------- mirror

# Copy the release Actions built (release.yml) from GitHub to GitLab, the
# origin the updater asks first. Until this runs, GitHub has the release and
# no installed copy hears about it.
#
# Only a published release: a draft is a release nobody has decided to ship
# yet, and the fixed `latest` slot this updates is what every installed copy
# reads.
if [ "$do_mirror" = 1 ]; then
  command -v gh >/dev/null || die "the release is read from GitHub; gh is needed"
  command -v jq >/dev/null || die "jq is needed to write the GitLab release"
  [ -n "${GITLAB_TOKEN:-}" ] || die "GITLAB_TOKEN is not set, so there is nowhere to mirror to"
  notes="$(notes_for)"
  [ -n "$notes" ] || die "no '## $version' section in CHANGELOG.md"

  step "Reading $tag from GitHub"
  draft="$(gh release view "$tag" --repo "$github_repo" --json isDraft --jq .isDraft)" \
    || die "GitHub has no release for $tag"
  [ "$draft" = false ] || die "$tag is still a draft on GitHub; publish it first"
  mirror="$(mktemp -d)"
  trap 'rm -rf "${work:-}" "${mirror:-}"' EXIT
  gh release download "$tag" --repo "$github_repo" --dir "$mirror" --pattern '*'
  ls -1 "$mirror" | sed 's/^/  /'

  step "Checking the downloads against SHA256SUMS"
  # What goes to GitLab is exactly what GitHub's manifest names, or nothing.
  [ -f "$mirror/SHA256SUMS" ] || die "the release has no SHA256SUMS"
  ( cd "$mirror" && sha256sum -c --strict SHA256SUMS ) || die "a download does not match SHA256SUMS"

  publish_gitlab "$mirror" "$notes"
fi

# ---------------------------------------------------------------- reminder

# The sync server is half of live editing and is deployed separately, by hand.
# Twice now a release has gone out with the client updated and the server left
# on an older build, and the symptom is not an error: the socket connects, the
# client sends into it, and nothing ever comes back. Both times it cost an
# afternoon before anybody thought to compare the two binaries.
if [ "$do_build" = 1 ] || [ "$do_publish" = 1 ]; then
  warn "aop-collaborate is deployed separately. If this release changes it, deploy it too,"
  warn "and check /api/health reports this version before concluding live editing is broken."
fi

step "Done"
echo "Artefacts: $dist"
