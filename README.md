# Package conveyor

**One packaging conveyor every project calls, not copies.** A project keeps one short declaration and
calls the conveyor at a pinned version; the conveyor builds, verifies, signs and publishes - Arch
(pacman) and Alpine (apk, for postmarketOS) repositories first.

Status: **in use** - lab-agent delivers through it (v0.1.47 was its first delivery). Next: snapall, then Alpine packages for postmarketOS. Its idea, decisions
(with what was rejected) and path are in [`data/`](data), shown in the
[Open Commons Observatory](https://open-commons-observatory.github.io/).

## Use

A project keeps one declaration, `packaging/conveyor.toml`, and calls the conveyor at a pinned version:

```yaml
  deliver:            # after the project cut a release tag
    uses: linux-package-distribution-oco/conveyor/.github/workflows/binaries.yml@v1
    with: { tag: ${{ needs.release.outputs.tag }} }
    permissions: { contents: write, id-token: write, attestations: write }
  publish:            # a signed pacman repository on the project's pages
    uses: linux-package-distribution-oco/conveyor/.github/workflows/publish.yml@v1
    with: { tag: ${{ needs.tag.outputs.tag }} }
    secrets: { REPO_SIGNING_KEY: ${{ secrets.REPO_SIGNING_KEY }} }
    permissions: { contents: read, pages: write, id-token: write }
```

The project keeps its build scripts, its PKGBUILD, its public key and its install test; the conveyor
does everything around them. `v1` moves with compatible improvements; `v1.x.y` never moves.

A release is said once it can be taken. The project's releaser makes it a draft, with its tag
(release-please: `"draft": true` and `"force-tag-creation": true`; release-plz: `git_release_draft = true`);
the conveyor attaches every file and then says the release. Whoever takes the newest release never
finds one with nothing to take, and needs to know nothing of how it was made.

### A new package repository, in one command

`conveyor init-repo OWNER/NAME` sets up a repository that calls the conveyor (Arch, publish.yml), so
no project copies setup steps again. Install it from a release tag:

```sh
cargo install --locked --git https://github.com/linux-package-distribution-oco/conveyor --tag v1.9.0 conveyor
```

In order, each step checked first, the whole plan shown, and refused before anything changes if a check
fails: the GitHub repository (created only after you type yes, its first commit a README), its clone,
GitHub Pages built by Actions, Actions allowed to make pull requests (for an upstream watch),
`.github/workflows/repos.yml` calling `publish.yml@v1` (unless a workflow already calls it), the
packaging key, and `packaging/conveyor.toml` naming the key's path and fingerprint (written, or only its
fingerprint set). Without `now` it changes nothing:

```sh
conveyor init-repo grenudi/NAME --checkout ~/Projects/grenudi/NAME --offline-copy ~/keys/NAME-repo.secret.asc        # the plan
conveyor init-repo grenudi/NAME --checkout ~/Projects/grenudi/NAME --offline-copy ~/keys/NAME-repo.secret.asc now    # do it
```

The packaging key is a key of its own (ed25519, two years, no subkey), made in a throwaway gpg home.
`--key` says what its trust rests on, and the plan's first line names it (`key standalone` or
`key certified`):

- `--key standalone` (the default): a plain key. Its trust is the fingerprint the project publishes
  in its README and on its page. Nothing waits on a person.
- `--key certified --certifier FPR`: the key is certified by your own key. Only that key's public half
  is read (`--certifier-key FILE`, or your gpg keyring). The command waits for the certification. If
  your certify tool is there (`--certify-tool`, `~/signing-tools/kernel-signing.sh` by default), it prints
  its one line, `bash TOOL certify FPR KEYFILE`, which writes the certified key back over KEYFILE; with an offline primary, plain gpg cannot certify. Otherwise it prints the
  three gpg lines, for a key held in gpg. After Enter it goes on only if the certification is on the
  key and verifies: by your whole fingerprint, not expired, not revoked. If not, it refuses and asks
  again.

The private half goes from gpg straight into the secret `REPO_SIGNING_KEY` and to the offline copy
(mode 600, never inside the checkout). It is never printed. The public half is left at
`packaging/repo/NAME-repo.asc`. A stop, an ended input, an error or an interrupt (Ctrl-C) before the
secret is set drops the key and takes its files away again. The files are left for you to commit
through a pull request; the closing line names the key mode and gives the fingerprint for the
README's install lines. `cli/tests/init_repo.rs` proves both modes end to end, with a fake gh and a
test key standing for yours.

### One shared Arch repository for several projects

One person's projects can share one signed pacman repository, as Arch's personal repositories do: one
section, one key the user trusts once (decision 2026-12-07-one-arch-repository-grenudi; the author's
is `[grenudi]`, kept in grenudi/arch-repository). Each project builds and tests its own packages and
attaches them, unsigned, to its release; the shared repository takes them, signs them and serves them.
A project holds no signing key.

The project, after it cut a release with its PKGBUILD attached (as for `publish.yml`):

```yaml
  arch-release:       # its packages built, listed with their sha256, attached to the release
    uses: linux-package-distribution-oco/conveyor/.github/workflows/arch-release.yml@v1
    with: { tag: ${{ needs.tag.outputs.tag }} }
    permissions: { contents: write }
```

A package whose `depends` come from a shared repository (as rust-ide-one's come from `[grenudi]`) names
it in `repositories`. Each is added the way its README tells a user: its key fetched from `key`,
refused unless it is the whole `fingerprint`, locally signed, and its section put after Arch's own with
`SigLevel = Required`, before `makepkg -s`. A section named as pacman's or Arch's own is refused.

```yaml
    with:
      tag: ${{ needs.tag.outputs.tag }}
      repositories: |
        [[repository]]
        name = "grenudi"
        server = "https://grenudi.github.io/arch-repository/$arch"
        fingerprint = "9D20247C632A47A6AEEA6753C388B6405FCCD5BE"
        key = "https://grenudi.github.io/arch-repository/key.asc"
```

Several releases may be built in one workflow run, one call each: each names its artifact after its tag
(`arch-release-packages-TAG`, a `/` or `:` in the tag made `-`). The PKGBUILD is the only file taken
from the release: a file it carries (a patch, a unit) is a `source=` URL pinned to the tag, which
makepkg checks against its sums (decision 2026-12-07-arch-release-fetches-only-the-pkgbuild).

A large package (Zed's build takes about an hour, tens of GB of disk and more memory than the runner has)
asks for more time and room: `timeout-minutes` (30 unless given, a hosted runner's limit is 360) and
`large-build: true`, which frees the runner's disk of toolchains the build never uses and adds 16 GB of
swap before the build.

```yaml
    with:
      tag: ${{ needs.tag.outputs.tag }}
      timeout-minutes: 120
      large-build: true
```

Its logic is the conveyor's own command, not workflow shell: the workflow checks out the conveyor at the
commit it was called at (`job.workflow_sha`), builds `cli/` and runs `conveyor arch repositories` and
`conveyor arch artifact TAG` (decision 2026-12-07-arch-logic-in-the-command), so a caller pinned at a tag
runs that tag's logic. `own-commit.yml`, called by the conveyor's tests, proves it on GitHub.

The shared repository is made with `conveyor init-repo OWNER/NAME --shared SECTION` (its workflow calls
`arch-repository.yml@v1` every six hours, on a change and by hand, one run at a time) and lists in its
declaration what it takes:

```toml
[repository]
name = "grenudi"        # the pacman section and its database: apart from every package name
fingerprint = "..."
key = "packaging/repo/arch-repository-repo.asc"

[[take]]
package = "osctrl"
project = "grenudi/osctrl-arch"
release = "latest"      # the newest release, a tag, or a tag pattern ("nil-v*")
```

A project releasing several packages, each under tags of its own, names a pattern: `release = "nil-v*"`
takes the newest release (by when it was published; never a draft or a pre-release) whose tag it
matches, `*` standing for any characters (with at least one character of a tag beside it), among the project's newest 100 releases.

Each run takes every listed package from its project's release (`arch-packages.sha256` first, then the
file it names whose `.PKGINFO` is that package), checks its sha256, signs it, builds one database
`SECTION.db` from them all and deploys - only when every signature verifies and every package live that
the declaration still takes is in the new site. A package whose release cannot be taken keeps the
version that is live (its signature checked) and stops no other; the run deploys the rest, then ends
failed, naming it. A name core or extra has is refused. Then each package is installed in a clean Arch
container by the README's lines marked `<!-- snippet:repo-pacman -->`, with one retry. A package the
declaration no longer takes is let go. `tests/arch/run.sh` runs both workflows' steps against two
fixture projects.

What it does not do: the name check is of each package's own name - a `provides`, `replaces` or
`conflicts` naming a core package is the project's to answer for. The pages are looked for at
`https://OWNER.github.io/NAME/` (no custom domain). GitHub pauses a schedule after 60 days without a
commit in the shared repository: run it by hand then (`gh workflow run repos.yml -R OWNER/NAME`), or
commit.

### Alpine, for postmarketOS phones

```yaml
  alpine:             # a signed apk repository on the project's pages
    uses: linux-package-distribution-oco/conveyor/.github/workflows/alpine.yml@v1
    with: { tag: ${{ needs.tag.outputs.tag }} }
    secrets: { APK_SIGNING_KEY: ${{ secrets.APK_SIGNING_KEY }} }
    permissions: { contents: read, pages: write, id-token: write }
```

```toml
[alpine]
apkbuild = "packaging/alpine/APKBUILD"       # pkgver and the checksums are filled in for the tag
key = "packaging/alpine/NAME-DATE.rsa.pub"   # the public half; the private half is APK_SIGNING_KEY
release = "3.24"                             # the Alpine the phones run (postmarketOS v26.06: 3.24)
archs = ["aarch64"]
```

The APKBUILD is built from the tag in an Alpine container that never sees the key; packaging and the
index are signed in a fresh container, the only one given the key. Nothing is deployed unless every
package and index verifies against the committed key; after the deploy, the page's own lines are run
in a clean Alpine container and the package must install at the tagged version.

#### One repository, several packages

A project may keep more than one package in the same pages: one declaration for each (`declaration:`
names it), one call for each, in a row. The APKBUILD's whole folder is copied, so the files beside it
(`source=`, `install=`) are found by abuild; the repository's signed index covers every package - the
ones kept from the live pages and the one just built - and the front page offers each of them. A run
replaces only the packages of its own APKBUILD (its subpackages too: they share its origin), never
another's.

```yaml
  alpine-health:
    uses: linux-package-distribution-oco/conveyor/.github/workflows/alpine.yml@v1
    with: { tag: ${{ needs.tag.outputs.health }} }
    secrets: { APK_SIGNING_KEY: ${{ secrets.APK_SIGNING_KEY }} }
    permissions: { contents: read, pages: write, id-token: write }
  alpine-shell:
    needs: alpine-health          # one after the other: both write the same pages
    if: ${{ !cancelled() && needs.alpine-health.result != 'failure' && needs.tag.outputs.shell != '' }}
    uses: linux-package-distribution-oco/conveyor/.github/workflows/alpine.yml@v1
    with: { tag: ${{ needs.tag.outputs.shell }}, declaration: packaging/shell/conveyor.toml }
    secrets: { APK_SIGNING_KEY: ${{ secrets.APK_SIGNING_KEY }} }
    permissions: { contents: read, pages: write, id-token: write }
```

Both declarations name the same `repo`, `release`, `archs` and `key` (and the same `[site] title`: the
front page is rewritten by each run). A run keeps the packages (every version) the live index lists, and its
declared `name` must be its APKBUILD's `pkgname`. A run stops before the deploy if a package is live
that its site does not hold at that version, or an architecture is live that its site has no index
for (two runs overlapped, or the archs differ). `tests/alpine/run.sh` proves all of it on two fixture
packages, with a local pages server.

The calls may sit in one workflow run: each names its artifacts after its package - the built
packages `alpine-NAME@ARCH`, the Pages bundle `github-pages-NAME-ATTEMPT` (deployed by that name) - so
each call publishes its own (from v1.3.1; before it, only the first call of a run deployed).

#### Every released version stays

A run adds its package to the repository and keeps every version the live index lists - of the other
packages and of its own - except the one it builds again (the same version released twice is one file) and
what `retire` names. So an image pinned to an older release can still be built: `apk add NAME=VERSION`
installs it from the same signed index, and the deploy is refused if any version that is live would be lost.
The front page names the release made last of each package (the package's record says which; with no record the page takes the highest by sort -V, which ranks a pre-release `_rc` above its release: a known limit). There is no count limit: a version leaves only by
`retire`, which the project declares (it owns what it still ships); a project that wants a limit asks for one
(`[alpine] keep`, not built yet). `tests/alpine/run.sh` proves it: three releases of one package, each version
installing by version in a clean Alpine. Released as v1.3.0.

#### What the page says of each package

The front page gives every package of the repository its licence, its origin and where its exact source
is - what the reader of a redistributed binary is owed (AGPL-3.0 section 6(d) asks for directions to the
source beside the object code). None of it is written by hand: the licence, the project url and the
version are the signed index's (`L:`, `U:`, `V:`); the origin is the APKBUILD's `# Origin: ...` comment line;
the source is its `source=` as abuild reads it for the release (the tarball at the public tag, for
sxmo-utils `lab-20261118.1` of the fork), and the APKBUILD with the files beside it at the release tag.
A run records the last two beside the index (`alpine/vRELEASE/REPO/origins/NAME.json`) and keeps the
records of the packages it does not build, as it keeps their files. A package published before the
conveyor kept a record shows its licence and url from the index and says the rest is not recorded, until
its next release. A project keeps the `# Origin:` line and its `license=`/`url=` in each APKBUILD (lab-tools
checks that in its CI); without the line the page says the origin is not stated. `tests/alpine/run.sh`
proves the page, the kept records and the not-recorded case on its fixtures.

#### Retiring a package

A package the project stops shipping stays in the live repository, and every other package's run would
keep it (and refuse a deploy that lost it). To drop it on purpose, say so in the declaration of the
package whose run does the dropping:

```toml
[alpine]
retire = ["sxmo-utils"]     # package names the live repository still holds and this project no longer ships
```

A run with `retire` does not fetch those packages' files, leaves them out of the signed index, the front
page and the lost-check; its deploy replaces the pages whole, so they are gone from the site. The names
must be package names, and a run cannot retire its own package. Take the line out if the package ever
comes back: a run that retires a name drops it. Anything else that would be lost is still refused.

The declaration is read at the release tag, so a retirement decided after the last tag is not in it yet.
The caller can say it in the call instead, for one run (`retire: sxmo-utils`, space-separated names); the
two lists are merged. lab-tools' `packages.yml` passes its manual run's `retire` input on.
