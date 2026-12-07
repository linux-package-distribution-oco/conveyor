#!/bin/sh
# The conveyor's own test of a shared Arch repository: the steps of arch-release.yml (a project's side)
# and arch-repository.yml (the shared repository's), taken out of the files with yq and run in order
# against releases and a pages site served on this machine - the same text a run runs, so the test
# cannot drift from the workflows (decision 2026-11-11-scripts-inline).
#
# Two projects release fixture packages; a shared repository, section [fixtrepo], takes them:
#   1  a/one releases fixt-one 1             -> [fixtrepo] serves fixt-one 1-1, which installs
#   2  b/two releases fixt-two 1 (split: fixt-two and fixt-two-extra), a/one releases fixt-one 2
#                                            -> all three, fixt-one at 2-1; the first run's site is refused
#   3  b/two's release 2 has a broken fixt-two -> fixt-two keeps 1-1 (live), fixt-two-extra 2-1 and
#                                               fixt-one 2-1 are served; the run then ends failed, naming it
#   4  the declaration no longer takes fixt-two-extra -> let go, said; the others kept
#   then d/dep releases fixt-dep, whose depends (fixt-one >= 2) only [fixtrepo] serves: not found without
#   the repositories input, built with it, refused when the key is not the fingerprint given
# And what is refused before anything is built: a repository named as a package it takes, a package
# taken twice, a take that is not one, and a name core or extra has.
#
# Each repository run: the plan step, the collect steps, the signing step, the front page, the signature
# check, the lost-check, a (local) deploy, and per package the verify job's install in a clean Arch.
#
# Needs: docker, yq (mikefarah), jq, curl, gpg, sha256sum, tar with zstd, cargo (the conveyor's command is built
# from this tree and put first on PATH, as the workflows build it at their own commit). No key but a throwaway one.
# ARCH_RELEASE_YML / ARCH_REPOSITORY_YML=path test other copies of the workflows.
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
release_yml="${ARCH_RELEASE_YML:-$here/../../.github/workflows/arch-release.yml}"
repository_yml="${ARCH_REPOSITORY_YML:-$here/../../.github/workflows/arch-repository.yml}"
FIXTURES="$here/fixtures"

fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok  $*"; }
for t in docker yq jq curl gpg sha256sum zstd cargo; do command -v "$t" >/dev/null || fail "$t is needed"; done
cargo build --locked --release --quiet --manifest-path "$here/../../cli/Cargo.toml" || fail "the conveyor's command does not build"
PATH="$here/../../cli/target/release:$PATH"; export PATH

tmp="$(mktemp -d)"
cname="conveyor-arch-test-www-$$"
user_image="conveyor-arch-test-user:$$"
cleanup() {
  docker rm -f "$cname" >/dev/null 2>&1 || true
  docker rmi -f "$user_image" >/dev/null 2>&1 || true
  # the containers ran as root: remove what they wrote the same way
  docker run --rm -v "$tmp:/t" alpine:3.24 sh -c 'rm -rf /t/* /t/.[!.]*' >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# the throwaway repository key: ed25519, as conveyor init-repo makes one; its public half committed
GNUPGHOME="$tmp/gnupg"; mkdir -m 700 "$GNUPGHOME"; export GNUPGHOME
gpg --batch --quiet --passphrase '' --quick-gen-key 'conveyor arch test <test@invalid>' ed25519 sign never 2>/dev/null
FINGERPRINT="$(gpg --batch --list-secret-keys --with-colons | awk -F: '/^fpr/{print $10; exit}')"
REPO_SIGNING_KEY="$(gpg --batch --armor --export-secret-keys "$FINGERPRINT")"
gpg --batch --armor --export "$FINGERPRINT" > "$tmp/repo.asc"

# one web server for both: the projects' releases (gh/, as github.com lays them out) and the shared
# repository's pages (pages/, replaced whole by a deploy)
mkdir -p "$tmp/www/gh" "$tmp/www/pages"
docker run -d --name "$cname" -p 127.0.0.1::8080 -v "$tmp/www:/www:ro" alpine:3.24 \
  sh -c 'apk add -q --no-cache busybox-extras && exec httpd -f -p 8080 -h /www' >/dev/null
port="$(docker port "$cname" 8080/tcp | head -1 | sed 's/.*://')"
RELEASES_BASE="http://127.0.0.1:$port/gh"
PAGES_BASE="http://127.0.0.1:$port/pages"
up=no
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do curl -s -o /dev/null "http://127.0.0.1:$port/" && { up=yes; break; }; sleep 2; done
[ "$up" = yes ] || fail "the local web server did not come up"
API_BASE="http://127.0.0.1:$port/api"; GH_TOKEN="a token the local server ignores"
export RELEASES_BASE PAGES_BASE API_BASE GH_TOKEN GITHUB_REPOSITORY_OWNER=nobody GITHUB_REPOSITORY=nobody/fixtrepo

# step FILE JOB NAME: the run text of that step, as the workflow says it
step() {
  S_JOB="$2" S_NAME="$3" yq -r '.jobs[strenv(S_JOB)].steps[] | select(.name == strenv(S_NAME)) | .run' "$1"
}
# run_step FILE JOB NAME DIR: run it in DIR with bash (the runner's shell), its declared env taken from
# this shell (a name it declares that this test does not provide is a failure: the step changed what it reads)
run_step() {
  text="$(step "$1" "$2" "$3")"
  [ -n "$text" ] && [ "$text" != null ] || fail "$2: no step named \"$3\" in $1"
  for k in $(S_JOB="$2" S_NAME="$3" yq -r '.jobs[strenv(S_JOB)].steps[] | select(.name == strenv(S_NAME)) | .env // {} | keys | .[]' "$1"); do
    eval "[ -n \"\${$k+x}\" ]" || fail "$2/$3 reads $k, which this test does not provide"
  done
  echo "--- $2: $3"
  ( cd "$4" && bash -c "$text" ) || fail "$2: $3"
}
# step_fails FILE JOB NAME DIR [SAYING]: the step must refuse, and say SAYING when it is given - a guard
# that never fires is no guard, and one that fires for another reason (a missing tool) proves nothing
step_fails() {
  text="$(step "$1" "$2" "$3")"
  [ -n "$text" ] && [ "$text" != null ] || fail "$2: no step named \"$3\" in $1"
  echo "--- $2: $3 (it must refuse)"
  if ( cd "$4" && bash -c "$text" ) > "$tmp/refused.txt" 2>&1; then cat "$tmp/refused.txt"; fail "$2: $3 passed where it must refuse"; fi
  cat "$tmp/refused.txt"
  [ -z "${5:-}" ] || grep -qF -- "$5" "$tmp/refused.txt" || fail "$2: $3 refused, but not saying: $5"
}

# release PROJECT FIXTURE VERSION TAG: the project's release - its PKGBUILD attached, then the
# arch-release steps: the repositories its depends come from read (REPOSITORIES, none when unset), built
# in a clean Arch, listed with their sha256, attached; it becomes the newest
release() {
  project="$1"; rel="$tmp/www/gh/$1/releases"
  mkdir -p "$rel/download/$4" "$tmp/proj-$4"
  sed "s/^pkgver=.*/pkgver=$3/" "$FIXTURES/$2/PKGBUILD" > "$rel/download/$4/PKGBUILD"
  ( export REPOSITORIES="${REPOSITORIES:-}"; run_step "$release_yml" build "The repositories the depends come from, read" "$tmp/proj-$4" )
  ( export TAG="$4" REPO="$project"; run_step "$release_yml" build "Build them from the release's own PKGBUILD, in a clean Arch container" "$tmp/proj-$4" )
  run_step "$release_yml" build "The packages, listed with their sha256" "$tmp/proj-$4"
  cp "$tmp/proj-$4"/out/*.pkg.tar.zst "$tmp/proj-$4/out/arch-packages.sha256" "$rel/download/$4/"
  rm -rf "$rel/latest" && mkdir -p "$rel/latest" && cp -R "$rel/download/$4" "$rel/latest/download"
}

# the shared repository's checkout: its declaration (the takes given), its key and its README
checkout() {
  dir="$1"; shift
  rm -rf "$dir"; mkdir -p "$dir/packaging/repo"; cp "$tmp/repo.asc" "$dir/packaging/repo/fixtrepo-repo.asc"
  { printf '[repository]\nname = "fixtrepo"\nfingerprint = "%s"\nkey = "packaging/repo/fixtrepo-repo.asc"\ntitle = "fixture packages"\n' "$FINGERPRINT"
    for t in "$@"; do printf '\n[[take]]\n%s\n' "$t"; done; } > "$dir/packaging/conveyor.toml"
  cat > "$dir/README.md" <<README
# fixtrepo

<!-- snippet:repo-pacman -->
\`\`\`sh
curl -fsSL $PAGES_BASE/key.asc -o /tmp/fixtrepo.asc
sudo pacman-key --add /tmp/fixtrepo.asc
sudo pacman-key --lsign-key $FINGERPRINT
printf '\n[fixtrepo]\nServer = $PAGES_BASE/\$arch\nSigLevel = Required\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Sy
\`\`\`
README
}

# plan DIR: the plan step on DIR's declaration; its outputs exported as the later steps read them
plan() {
  : > "$1/plan.out"
  ( export DECLARATION=packaging/conveyor.toml GITHUB_OUTPUT="$1/plan.out"; run_step "$repository_yml" plan "The declaration, read" "$1" ) >/dev/null
  out() { sed -n "s/^$1=//p" "$2/plan.out"; }
  REPO="$(out name "$1")"; KEY="$(out key "$1")"; TITLE="$(out title "$1")"
  TAKES="$(out takes "$1")"; PACKAGES="$(out packages "$1")"
  export REPO KEY TITLE TAKES PACKAGES FINGERPRINT
}

# a clean Arch with a user's tools (the verify job's first step), made once and started fresh per package
docker run --name "$cname-user" archlinux:latest bash -euo pipefail -c "$(step "$repository_yml" verify "A user's tools")" >/dev/null ||
  fail "verify: a user's tools"
docker commit "$cname-user" "$user_image" >/dev/null && docker rm "$cname-user" >/dev/null

# repository DIR TAKE...: one run of arch-repository.yml for that declaration, deployed and verified
repository() {
  dir="$1"; shift
  checkout "$dir" "$@"
  plan "$dir"
  run_step "$repository_yml" collect "No package named as one of Arch's own" "$dir"
  run_step "$repository_yml" collect "Each package from its project's release, checked" "$dir"
  run_step "$repository_yml" collect "A failed package keeps its last good version" "$dir"
  : > "$dir/said.out"
  ( export GITHUB_OUTPUT="$dir/said.out"; run_step "$repository_yml" collect "What was taken, said" "$dir" )
  TAKEN="$(sed -n 's/^taken=//p' "$dir/said.out")"; FAILED="$(sed -n 's/^failed=//p' "$dir/said.out")"
  export REPO_SIGNING_KEY
  run_step "$repository_yml" sign "Sign (this step has the key, and runs only gpg and repo-add)" "$dir"
  run_step "$repository_yml" publish "The front page, the key, and the repository" "$dir"
  run_step "$repository_yml" publish "Nothing is deployed unless every signature verifies" "$dir"
  run_step "$repository_yml" publish "Nothing already live is lost" "$dir"
  # the deploy: the pages replaced by this run's site, as Pages replaces them
  docker run --rm -v "$tmp/www/pages:/p" -v "$dir/site:/s:ro" alpine:3.24 sh -c 'rm -rf /p/* /p/.[!.]* ; cp -a /s/. /p/'
  # the verify job, per package: a clean Arch, the page's own lines, that package installed
  text="$(step "$repository_yml" verify "The page's own lines, then this package, as a person installs it")"
  printf '%s' "$TAKEN" | jq -r '.[] | "\(.package) \(.version)"' > "$dir/verify.txt"
  [ -s "$dir/verify.txt" ] || fail "verify: the run took no package to install"
  while read -r p v; do
    docker run --rm --network host -e PKG="$p" -e VERSION="$v" -e REPO -e PAGES_BASE -e GITHUB_REPOSITORY_OWNER -e GITHUB_REPOSITORY \
      "$user_image" bash -c "$text" < /dev/null || fail "verify: $p $v does not install from [$REPO]"
  done < "$dir/verify.txt"
}

# live: the packages the live database lists, as "name version" lines, sorted
live() {
  curl -fsS -o "$tmp/live.db" "$PAGES_BASE/x86_64/fixtrepo.db" &&
    tar -xOf "$tmp/live.db" --wildcards '*/desc' | awk 'BEGIN { RS = ""; FS = "\n" } $1 == "%NAME%" { n = $2 } $1 == "%VERSION%" { print n, $2 }' | sort
}
expect_live() { got="$(live | tr '\n' ',')"; [ "$got" = "$1" ] || fail "$2: the live repository lists '$got', not '$1'"; }

one='package = "fixt-one"
project = "a/one"'
two='package = "fixt-two"
project = "b/two"
release = "v1"'
extra='package = "fixt-two-extra"
project = "b/two"
release = "v1"'

# 1: the first package
release a/one fixt-one 1 v1
repository "$tmp/r1" "$one"
expect_live "fixt-one 1-1," "run 1"
[ "$(printf '%s' "$FAILED" | jq length)" = 0 ] || fail "run 1 failed a package: $FAILED"
[ -f "$tmp/www/pages/x86_64/fixtrepo.db" ] && [ ! -e "$tmp/www/pages/x86_64/fixt-one.db" ] || fail "the database is not named after the repository"
grep -qF '[fixtrepo]' "$tmp/www/pages/index.html" && grep -qF 'fixt-one</code> 1-1' "$tmp/www/pages/index.html" || fail "the front page does not name the section and the package"
ok "run 1: [fixtrepo] - named for the repository, not the package - serves fixt-one 1-1, signed, and it installs"

# 2: a second project's split package beside it, and a newer release of the first
release b/two fixt-two 1 v1
release a/one fixt-one 2 v2
repository "$tmp/r2" "$one" "$two" "$extra"
expect_live "fixt-one 2-1,fixt-two 1-1,fixt-two-extra 1-1," "run 2"
ok "run 2: a second project's two packages are served beside the first, which moved to its newest release"
( PACKAGES="$(jq -nc '["fixt-one", "fixt-two", "fixt-two-extra"]')"; export PACKAGES; step_fails "$repository_yml" publish "Nothing already live is lost" "$tmp/r1" "not in this site: fixt-two fixt-two-extra" )
ok "refused: the first run's site, deployed now, would lose fixt-two and fixt-two-extra"

# 3: a release whose package does not match its list keeps the last good one; the others go on
release b/two fixt-two 2 v2
printf 'not the package' >> "$tmp/www/gh/b/two/releases/latest/download/$(cd "$tmp/www/gh/b/two/releases/latest/download" && ls fixt-two-2-*.pkg.tar.zst)"
latest_two='package = "fixt-two"
project = "b/two"'
latest_extra='package = "fixt-two-extra"
project = "b/two"'
repository "$tmp/r3" "$one" "$latest_two" "$latest_extra"
expect_live "fixt-one 2-1,fixt-two 1-1,fixt-two-extra 2-1," "run 3"
printf '%s' "$FAILED" | jq -e 'length == 1 and .[0].package == "fixt-two" and (.[0].why | test("sha256"))' >/dev/null || fail "run 3 does not name fixt-two's sha256 as what failed: $FAILED"
grep -qF 'fixt-two</code> 1-1 - kept as it was' "$tmp/www/pages/index.html" || fail "the front page does not say fixt-two was kept as it was"
( export FAILED; step_fails "$repository_yml" taken "A package whose release could not be taken ends the run failed, after the others were served" "$tmp/r3" "FAILED fixt-two" )
ok "run 3: a broken fixt-two keeps its live 1-1; fixt-one and fixt-two-extra are served; the run ends failed, naming it"

# 4: a package the declaration no longer takes is let go
repository "$tmp/r4" "$one" "$latest_two"
expect_live "fixt-one 2-1,fixt-two 1-1," "run 4"
ok "run 4: fixt-two-extra, no longer taken, is let go; the others are kept"

# a package whose depends only the shared repository serves (fixt-dep needs fixt-one >= 2, live in [fixtrepo])
build_dep() {  # TAG TOML: the read step of d/dep's release TAG, with TOML as its repositories, in its own directory
  mkdir -p "$tmp/www/gh/d/dep/releases/download/$1" "$tmp/dep-$1"
  cp "$FIXTURES/fixt-dep/PKGBUILD" "$tmp/www/gh/d/dep/releases/download/$1/PKGBUILD"
  ( export REPOSITORIES="$2"; run_step "$release_yml" build "The repositories the depends come from, read" "$tmp/dep-$1" )
}
build_dep_step() { (export TAG="$1" REPO=d/dep; "$2" "$release_yml" build "Build them from the release's own PKGBUILD, in a clean Arch container" "$tmp/dep-$1" ${3:+"$3"}); }
fixtrepo="[[repository]]
name = \"fixtrepo\"
server = \"$PAGES_BASE/\$arch\"
fingerprint = \"$FINGERPRINT\"
key = \"$PAGES_BASE/key.asc\""
build_dep d0 ''
build_dep_step d0 step_fails "target not found: fixt-one"
ok "refused: without the shared repository, a depends only it serves is not found"
build_dep d1 "$fixtrepo"
build_dep_step d1 run_step
built="$(ls "$tmp"/dep-d1/out/fixt-dep-1-1-any.pkg.tar.zst)" || fail "fixt-dep was not built"
[ "$(tar -xOf "$built" usr/share/fixt-dep/built-against)" = 2-1 ] || fail "fixt-dep was not built against fixt-one 2-1 from [fixtrepo]"
ok "a depends only [fixtrepo] serves is installed from it, its key trusted by the whole fingerprint, and the package builds"
other="$(printf '%s' "$FINGERPRINT" | tr '0-9A-F' 'A-F0-9A-F0-9')"
refused_repositories() {  # WHAT TOML [SAYING]: the read step must refuse it
  mkdir -p "$tmp/dep-neg"
  ( export REPOSITORIES="$2"; step_fails "$release_yml" build "The repositories the depends come from, read" "$tmp/dep-neg" "${3:-}" ) > "$tmp/dep-neg.txt" 2>&1 ||
    { cat "$tmp/dep-neg.txt"; fail "the read step did not refuse $1 as it must"; }
  ok "refused: $1"
}
refused_repositories "repositories with no [[repository]]" 'name = "fixtrepo"' "only [[repository]]"
refused_repositories "a [repository] that is not a [[repository]]" '[repository]
name = "fixtrepo"' "no [[repository]]"
refused_repositories "a section named as Arch's own (core)" "$(printf '%s' "$fixtrepo" | sed 's/^name = .*/name = "core"/')" "needs name"
refused_repositories "a fingerprint that is not whole" "$(printf '%s' "$fixtrepo" | sed "s/$FINGERPRINT/${FINGERPRINT#????????}/")" "needs name"
refused_repositories "a key that is not a URL" "$(printf '%s' "$fixtrepo" | sed 's|^key = .*|key = "key.asc"|')" "needs name"
refused_repositories "a section named twice" "$fixtrepo
$fixtrepo" "named twice"
refused_repositories "a repository whose key is not the fingerprint given" "$(printf '%s' "$fixtrepo" | sed "s/$FINGERPRINT/$other/")" "[fixtrepo] is not trusted: the key at $PAGES_BASE/key.asc is not $other: it holds $FINGERPRINT"
mkdir -p "$tmp/dep-blank" && ( export REPOSITORIES='
  '; run_step "$release_yml" build "The repositories the depends come from, read" "$tmp/dep-blank" ) | grep -q "no repository beside Arch's own" &&
  [ ! -s "$tmp/dep-blank/repositories/pacman.conf" ] || fail "repositories of blanks alone are not read as none"
ok "repositories of blanks alone are none"

# each call names its artifact after its tag, so two calls in one run never collide; what an artifact
# name may not hold becomes -
mkdir -p "$tmp/artifact" && : > "$tmp/artifact/out"
( export TAG='nil-v2026.07.23-1' GITHUB_OUTPUT="$tmp/artifact/out"; run_step "$release_yml" build "The artifact, named after the tag" "$tmp/artifact" )
( export TAG='pkg/v1:"x"' GITHUB_OUTPUT="$tmp/artifact/out"; run_step "$release_yml" build "The artifact, named after the tag" "$tmp/artifact" )
[ "$(cat "$tmp/artifact/out")" = 'artifact=arch-release-packages-nil-v2026.07.23-1
artifact=arch-release-packages-pkg-v1--x-' ] || fail "the artifacts are not named after their tags: $(cat "$tmp/artifact/out")"
ok "the artifact is named after its tag (arch-release-packages-nil-v2026.07.23-1), a / or : made -"

# what the plan step refuses: a declaration that is not one
refused_plan() {  # WHAT TAKE...: the plan step must refuse that declaration
  what="$1"; shift
  checkout "$tmp/neg" "$@"
  ( export DECLARATION=packaging/conveyor.toml GITHUB_OUTPUT="$tmp/neg/plan.out"; step_fails "$repository_yml" plan "The declaration, read" "$tmp/neg" ) >/dev/null 2>&1 ||
    fail "the plan step takes $what"
  ok "refused: $what"
}
refused_plan "a repository named as a package it takes" 'package = "fixtrepo"
project = "a/one"'
refused_plan "a package taken twice" "$one" "$one"
refused_plan "a take with no project" 'package = "fixt-one"'
refused_plan "a project that is not OWNER/NAME" 'package = "fixt-one"
project = "one"'
refused_plan "a package name that is not one" 'package = "Fixt One"
project = "a/one"'
refused_plan "a declaration that takes nothing"
refused_plan "a release pattern with no character of a tag (*)" 'package = "fixt-one"
project = "a/one"
release = "*"'
checkout "$tmp/neg" "$one"; sed -i 's/^fingerprint = .*/fingerprint = "x"/' "$tmp/neg/packaging/conveyor.toml"
( export DECLARATION=packaging/conveyor.toml GITHUB_OUTPUT="$tmp/neg/plan.out"; step_fails "$repository_yml" plan "The declaration, read" "$tmp/neg" ) >/dev/null 2>&1 || fail "the plan step takes a fingerprint that is not one"
ok "refused: a fingerprint that is not one"

# a name core has (bash): refused before anything is taken
( PACKAGES="$(jq -nc '["fixt-one", "bash"]')"; export PACKAGES; step_fails "$repository_yml" collect "No package named as one of Arch's own" "$tmp/r4" "core or extra already has: bash" )
ok "refused: a package named as one in core (bash)"

# a take the release does not hold, with nothing live of it: failed, the others taken
checkout "$tmp/r5" "$one" 'package = "fixt-three"
project = "a/one"'
plan "$tmp/r5"
run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r5"
run_step "$repository_yml" collect "A failed package keeps its last good version" "$tmp/r5"
grep -q '^fixt-three	.*the release has no package fixt-three' "$tmp/r5/failed.txt" || fail "a package the release does not hold is not named as failed: $(cat "$tmp/r5/failed.txt")"
grep -q '^fixt-one 2-1 a/one latest$' "$tmp/r5/taken/taken.txt" && ! grep -q fixt-three "$tmp/r5/taken/taken.txt" || fail "taken: $(cat "$tmp/r5/taken/taken.txt")"
ok "a package the release does not hold fails alone; the others are taken"

# a take naming a tag pattern: the newest release (not a draft, not a pre-release) whose tag it matches,
# as the API lists a/one's releases (served here as GitHub's API serves them: newest first, 100 a page)
mkdir -p "$tmp/www/api/repos/a/one"
cat > "$tmp/www/api/repos/a/one/releases" <<'JSON'
[{"tag_name": "v3", "draft": true, "prerelease": false, "published_at": null},
 {"tag_name": "v2-rc", "draft": false, "prerelease": true, "published_at": "2026-12-07T03:00:00Z"},
 {"tag_name": "v2", "draft": false, "prerelease": false, "published_at": "2026-12-07T02:00:00Z"},
 {"tag_name": "v1", "draft": false, "prerelease": false, "published_at": "2026-12-07T01:00:00Z"},
 {"tag_name": "w9", "draft": false, "prerelease": false, "published_at": "2026-12-07T04:00:00Z"}]
JSON
checkout "$tmp/r8" 'package = "fixt-one"
project = "a/one"
release = "v*"' 'package = "fixt-two"
project = "a/one"
release = "x*"'
plan "$tmp/r8"
run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r8"
grep -qx 'fixt-one 2-1 a/one v2' "$tmp/r8/taken/taken.txt" || fail "release v* did not take fixt-one 2-1 from v2: $(cat "$tmp/r8/taken/taken.txt")"
grep -q "^fixt-two	a/one (x\*): no release's tag matches x\*" "$tmp/r8/failed.txt" || fail "a pattern no release matches is not named as failed: $(cat "$tmp/r8/failed.txt")"
ok "a take of release v* takes the newest release it matches (v2: not the draft v3, not the pre-release v2-rc, not w9); one no release matches fails alone"
# a . in a pattern is a dot, not any character: v1.* does not match the newer release v1x2; and a project
# whose releases cannot be listed (no API answer for b/two here) fails that package alone
printf '%s\n' '[{"tag_name": "v1x2", "draft": false, "prerelease": false, "published_at": "2026-12-07T09:00:00Z"},' \
  ' {"tag_name": "v1", "draft": false, "prerelease": false, "published_at": "2026-12-07T01:00:00Z"}]' > "$tmp/www/api/repos/a/one/releases"
checkout "$tmp/r9" 'package = "fixt-one"
project = "a/one"
release = "v1.*"' 'package = "fixt-two"
project = "b/two"
release = "v*"'
plan "$tmp/r9"
run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r9"
grep -q "^fixt-one	a/one (v1\.\*): no release's tag matches v1\.\*" "$tmp/r9/failed.txt" || fail "v1.* matched v1x2 or v1: $(cat "$tmp/r9/failed.txt" "$tmp/r9/taken/taken.txt")"
grep -q "^fixt-two	b/two (v\*): its releases could not be listed" "$tmp/r9/failed.txt" || fail "a project whose releases cannot be listed is not named as failed: $(cat "$tmp/r9/failed.txt")"
ok "a . in a pattern is a dot (v1.* takes neither v1x2 nor v1); a project whose releases cannot be listed fails alone"

checkout "$tmp/neg" "$one"; sed -i 's/^name = "fixtrepo"/name = "core"/' "$tmp/neg/packaging/conveyor.toml"
( export DECLARATION=packaging/conveyor.toml GITHUB_OUTPUT="$tmp/neg/plan.out"; step_fails "$repository_yml" plan "The declaration, read" "$tmp/neg" "pacman's or Arch's own section" ) >/dev/null 2>&1 ||
  fail "the plan step takes a section named core"
ok "refused: a section named as one of Arch's own (core)"

# a release crafted by hand (c/three, tag TAG): the files given, each by the name given, and the list of
# their sha256 as arch-release.yml writes it; then the take step on a declaration taking PACKAGE from it
crafted() {  # TAG PACKAGE NAME=FILE...: the take step's failed.txt line for PACKAGE
  tag="$1"; pkg="$2"; shift 2
  d="$tmp/www/gh/c/three/releases/download/$tag"; rm -rf "$d"; mkdir -p "$d"
  for nf in "$@"; do cp "${nf#*=}" "$d/${nf%%=*}"; done
  ( cd "$d" && sha256sum -- *.pkg.tar.zst > arch-packages.sha256 )
  checkout "$tmp/r6" "package = \"$pkg\"
project = \"c/three\"
release = \"$tag\""
  plan "$tmp/r6"
  run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r6" >/dev/null
  [ ! -s "$tmp/r6/taken/taken.txt" ] || fail "release $tag: $pkg was taken: $(cat "$tmp/r6/taken/taken.txt")"
  cat "$tmp/r6/failed.txt"
}
one1="$(ls "$tmp"/www/gh/a/one/releases/download/v1/fixt-one-1-1-*.pkg.tar.zst)"
one2="$(ls "$tmp"/www/gh/a/one/releases/download/v2/fixt-one-2-1-*.pkg.tar.zst)"
crafted c1 fixt-three "fixt-three-1-1-any.pkg.tar.zst=$one1" | grep -q 'the release has no package fixt-three' ||
  fail "a file named fixt-three whose .PKGINFO says fixt-one is taken for fixt-three"
ok "a file is taken by its .PKGINFO name, not its file name"
crafted c2 fixt-one "fixt-one-1-1-any.pkg.tar.zst=$one1" "fixt-one-2-1-any.pkg.tar.zst=$one2" | grep -q 'the release has two files of fixt-one' ||
  fail "a release with two files of one package is taken"
ok "a release with two files of one package fails it"
mkdir -p "$tmp/www/gh/c/three/releases/download/c3" && cp "$one1" "$tmp/www/gh/c/three/releases/download/c3/"
printf '%s  %s\n' "$(sha256sum "$one1" | cut -d' ' -f1)" "../fixt-one-1-1-any.pkg.tar.zst" > "$tmp/www/gh/c/three/releases/download/c3/arch-packages.sha256"
checkout "$tmp/r6" 'package = "fixt-one"
project = "c/three"
release = "c3"'
plan "$tmp/r6"
run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r6" >/dev/null
[ ! -s "$tmp/r6/taken/taken.txt" ] || fail "a list naming ../ is taken: $(cat "$tmp/r6/taken/taken.txt")"
grep -q "the list names '../fixt-one-1-1-any.pkg.tar.zst', not a package file" "$tmp/r6/failed.txt" || fail "a list naming ../ is taken: $(cat "$tmp/r6/failed.txt")"
ok "a list naming a path, not a file, fails it"

# the keep step takes nothing from a live database whose signature does not verify
cp "$tmp/www/pages/x86_64/fixtrepo.db.sig" "$tmp/good.sig"
docker run --rm -v "$tmp/www/pages:/p" alpine:3.24 sh -c 'cp /p/x86_64/fixtrepo.files.sig /p/x86_64/fixtrepo.db.sig'
checkout "$tmp/r7" 'package = "fixt-two"
project = "b/two"'
plan "$tmp/r7"
run_step "$repository_yml" collect "Each package from its project's release, checked" "$tmp/r7" >/dev/null
step_fails "$repository_yml" collect "A failed package keeps its last good version" "$tmp/r7" "the live database's signature does not verify"
docker run --rm -v "$tmp/www/pages:/p" -v "$tmp/good.sig:/g:ro" alpine:3.24 sh -c 'cp /g /p/x86_64/fixtrepo.db.sig'
ok "refused: keeping from a live database whose signature does not verify"

echo "all ok"
