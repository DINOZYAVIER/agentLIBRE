# A release in one command (AGL-158): `nix run .#release -- <next>`.
# It releases the version of Cargo.toml without `-develop` (D2), checks it
# (D4), tags it signed (D3), moves master to it (D5) and puts
# `<next>-develop` on develop (D6). It pushes nothing.

die() {
  echo "release: $*" >&2
  exit 1
}

[ $# -eq 1 ] || die "usage: nix run .#release -- <next>"
next=$1
[[ $next =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "<next> is a version x.y.z, not '$next'"

cd "$(git rev-parse --show-toplevel)"
workspace=Cargo.toml
chat=crates/agentlibre-chat/Cargo.toml

# The version line of a TOML section.
version_in() {
  sed -n "/^\[$2\]/,/^\[/ s/^version = \"\(.*\)\"$/\1/p" "$1"
}

# Both workspaces take a version, and their locks follow it.
set_version() {
  sed -i "/^\[workspace\.package\]/,/^\[/ s/^version = \".*\"$/version = \"$1\"/" "$workspace"
  sed -i "/^\[package\]/,/^\[/ s/^version = \".*\"$/version = \"$1\"/" "$chat"
  cargo update --workspace --offline --quiet
  (cd "$(dirname "$chat")" && cargo update --workspace --offline --quiet)
}

# The refusals, before any change (D7), and the fast-forward of master (D5).
branch=$(git symbolic-ref --short -q HEAD || true)
[ "$branch" = develop ] || die "not on develop but on ${branch:-a detached HEAD}"
[ -z "$(git status --porcelain)" ] || die "the tree is dirty"
current=$(version_in "$workspace" 'workspace\.package')
[ "$current" = "$(version_in "$chat" package)" ] ||
  die "$workspace and $chat disagree on the version"
[[ $current == *-develop ]] || die "the version $current has no -develop"
version=${current%-develop}
! git rev-parse -q --verify "refs/tags/v$version" >/dev/null || die "the tag v$version exists"
[ "$next" != "$version" ] &&
  [ "$(printf '%s\n%s\n' "$version" "$next" | sort -V | tail -n 1)" = "$next" ] ||
  die "<next> $next is not above $version"
git merge-base --is-ancestor master HEAD || die "master is not behind develop: no fast-forward"

# The tasks since the previous release (D3).
previous=$(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || true)
tasks=$(git log --format='%s%n%b' ${previous:+"$previous..HEAD"} |
  grep -oE 'AGL-[0-9]+' | sort -t- -k2,2n -u | paste -sd, - | sed 's/,/, /g' || true)
subject="chore(release): version $version"
body="Tasks: ${tasks:-none}."

set_version "$version"
git commit --quiet --all --message "$subject" --message "$body"
echo "release: committed $version; running nix flake check"
nix flake check || die "nix flake check failed: the release commit stays, no tag is made"
git tag --sign "v$version" --message "$subject" --message "$body"
git branch --force master HEAD

set_version "$next-develop"
git commit --quiet --all --message "chore(version): $next-develop" \
  --message "After v$version develop carries the next version."

echo "release: v$version tagged, master at it, develop at $next-develop."
echo "release: nothing is pushed: git push origin develop master v$version"
