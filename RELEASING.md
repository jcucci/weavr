# Releasing `weavr`

This document describes the repeatable process for versioning, tagging, building cross-platform binaries, publishing GitHub Releases, and publishing workspace crates to `crates.io`.

## Workspace Crates & Publish Order

All eight workspace crates are versioned in lockstep via `[workspace.package].version` in [`Cargo.toml`](./Cargo.toml) and published to `crates.io` in strict dependency order:

| Order | Package Name (`crates.io`) | Directory | Artifact |
| ---: | :--- | :--- | :--- |
| 1 | `weavr-core` | `crates/weavr-core` | Pure deterministic conflict domain model & merge engine |
| 2 | `weavr-vcs` | `crates/weavr-vcs` | VCS abstraction trait (backend-agnostic operations) |
| 3 | `weavr-git` | `crates/weavr-git` | Git repository discovery, conflict detection, and staging |
| 4 | `weavr-jj` | `crates/weavr-jj` | Jujutsu (`jj`) integration |
| 5 | `weavr-ai` | `crates/weavr-ai` | Optional legacy direct LLM API providers |
| 6 | `weavr-ast` | `crates/weavr-ast` | Language & manifest AST structural mergers (Rust, C#, TS, Go, TOML, JSON) |
| 7 | `weavr-tui` | `crates/weavr-tui` | Interactive Ratatui merge & proposal review interface |
| 8 | `weavr-cli` | `crates/weavr-cli` | CLI binary (`weavr`) with `[package.metadata.binstall]` |

> The bare `weavr` name is already taken on `crates.io` by an unrelated package, so the CLI crate is published as `weavr-cli` while installing the `weavr` binary (`cargo binstall weavr-cli` / `cargo install --locked weavr-cli`).

## Automated Release Guards

Pushing a `v*` tag triggers [`.github/workflows/release.yml`](./.github/workflows/release.yml). Before building or publishing anything, the `validate` job enforces:

1. **Valid SemVer tag:** Matches `vX.Y.Z` (stable) or `vX.Y.Z-<pre>` (pre-release, e.g., `v1.0.0-rc.1`).
2. **Workspace version sync & crates.io metadata:** `[workspace.package].version`, all eight crate versions, and all seven internal `[workspace.dependencies]` versions in [`Cargo.toml`](./Cargo.toml) match the tag version without the leading `v`. Every crate has `description`, `license`, `repository`, and `readme`, and `weavr-cli` defines `[package.metadata.binstall]`.
3. **Commit on `main`:** The tagged commit must be an ancestor of `origin/main`.
4. **Green CI on `main`:** The [`CI`](./.github/workflows/ci.yml) workflow must have completed successfully on `main` for the exact tagged commit, with `Check`, `Format`, `Clippy`, `Test`, `Test (macos-latest)`, `Test (windows-latest)`, and `Documentation` all passing.
5. **Changelog entry:** Stable releases (`vX.Y.Z`) require a non-empty `## [X.Y.Z] - YYYY-MM-DD` section in [`CHANGELOG.md`](./CHANGELOG.md) (verified with [`scripts/extract-changelog.sh`](./scripts/extract-changelog.sh)). Pre-releases fall back to `## [Unreleased]` or GitHub-generated release notes if no explicit version heading is present.

## Release Target Matrix

The `build` job produces stripped release binaries (`[profile.release]` uses `lto = "thin"`, `codegen-units = 1`, `strip = true`) with default features (`jj`, `ast-all`, `mcp`) and zero HTTP/LLM API dependencies:

| Target Triple | Runner | Archive |
| :--- | :--- | :--- |
| `x86_64-unknown-linux-gnu` | `ubuntu-22.04` | `weavr-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |
| `x86_64-unknown-linux-musl` | `ubuntu-22.04` (`musl-tools`) | `weavr-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz` |
| `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` | `weavr-vX.Y.Z-aarch64-unknown-linux-gnu.tar.gz` |
| `aarch64-unknown-linux-musl` | `ubuntu-24.04-arm` (`musl-tools`) | `weavr-vX.Y.Z-aarch64-unknown-linux-musl.tar.gz` |
| `x86_64-apple-darwin` | `macos-latest` (cross) | `weavr-vX.Y.Z-x86_64-apple-darwin.tar.gz` |
| `aarch64-apple-darwin` | `macos-latest` | `weavr-vX.Y.Z-aarch64-apple-darwin.tar.gz` |
| `x86_64-pc-windows-msvc` | `windows-latest` | `weavr-vX.Y.Z-x86_64-pc-windows-msvc.zip` |
| `aarch64-pc-windows-msvc` | `windows-11-arm` | `weavr-vX.Y.Z-aarch64-pc-windows-msvc.zip` |

All eight archives are checksummed into `SHA256SUMS` and attached to the GitHub Release before `publish-crates` runs, so `cargo binstall weavr-cli` resolves pre-built binaries as soon as `weavr-cli` is published on `crates.io`.

---

## One-Time `crates.io` Setup (OIDC Trusted Publishing)

`publish-crates` supports **OIDC Trusted Publishing** (`rust-lang/crates-io-auth-action`) with an automatic fallback to a `CARGO_REGISTRY_TOKEN` secret for initial crate bootstrapping.

1. **Verify crates.io email:** Confirm your email address is verified at `https://crates.io/settings/profile` (crates.io rejects publishes with `400 Bad Request` if unverified).
2. **GitHub Environment:** Create a GitHub repository environment named `release` (**Settings -> Environments -> `release`**), optionally restricting deployment tags to `v*` and/or requiring maintainer approval.
3. **Initial bootstrap (`v1.0.0`):** Because `crates.io` requires each crate to exist before Trusted Publishing can be attached to it, either:
   - Temporarily store a `publish-new` + `publish-update` token in the `release` environment (or repository) secret `CARGO_REGISTRY_TOKEN` for the first tag push, **or**
   - Publish the initial `1.0.0` versions once manually in strict dependency order (`weavr-core` -> `weavr-vcs` -> `weavr-git` -> `weavr-jj` -> `weavr-ai` -> `weavr-ast` -> `weavr-tui` -> `weavr-cli`).
4. **Enable Trusted Publishing on `crates.io`:** For **each** of the eight crates (`weavr-core`, `weavr-vcs`, `weavr-git`, `weavr-jj`, `weavr-ai`, `weavr-ast`, `weavr-tui`, `weavr-cli`), open **Settings -> Trusted Publishing** on `crates.io` and add:
   - **Repository owner:** `jcucci`
   - **Repository name:** `weavr`
   - **Workflow filename:** `release.yml`
   - **Environment name:** `release`
5. **Remove bootstrap secret:** Delete `CARGO_REGISTRY_TOKEN` from GitHub once Trusted Publishing is configured on all eight crates so all subsequent releases use short-lived OIDC credentials.

---

## Step-by-Step Release Checklist

### 1. Prepare the Release PR

Create a release branch (never commit directly to `main`):

```bash
git checkout main
git pull --ff-only origin main
git checkout -b chore/release-vX.Y.Z
```

1. **Bump workspace versions** in [`Cargo.toml`](./Cargo.toml):
   - Update `[workspace.package].version = "X.Y.Z"`
   - Update all seven internal `[workspace.dependencies]` entries (`weavr-core`, `weavr-vcs`, `weavr-git`, `weavr-jj`, `weavr-ai`, `weavr-ast`, `weavr-tui`) to `version = "X.Y.Z"`
2. **Sync `Cargo.lock`**:
   ```bash
   cargo check --workspace
   ```
3. **Update [`CHANGELOG.md`](./CHANGELOG.md)**:
   - Move items from `## [Unreleased]` under a new `## [X.Y.Z] - YYYY-MM-DD` heading and update comparison links at the bottom.
   - Leave an empty `## [Unreleased]` section at the top.
   - Verify extraction locally:
     ```bash
     bash scripts/extract-changelog.sh X.Y.Z
     ```
4. **Run local pre-flight checks**:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --locked --workspace --all-targets -- -D warnings
   cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
   cargo clippy --locked -p weavr-cli --all-targets --no-default-features -- -D warnings
   cargo test --locked --workspace
   cargo test --locked --workspace --all-features
   cargo test --locked -p weavr-cli --no-default-features
   RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
   cargo package --locked -p weavr-core
   cargo publish --dry-run --locked -p weavr-core
   cargo package --locked -p weavr-vcs
   cargo publish --dry-run --locked -p weavr-vcs
   cargo package --workspace --locked --no-verify
   ```
5. **Commit, push, and merge the PR** to `main`:
   ```bash
   git commit -am "chore(release): prepare vX.Y.Z"
   git push -u origin chore/release-vX.Y.Z
   ```

### 2. Wait for CI on `main` (and Optional Dry-Run)

1. Wait until all required CI jobs (`Check`, `Format`, `Clippy`, `Test`, `Test (macos-latest)`, `Test (windows-latest)`, `Documentation`) finish green on `main` for the merge commit.
2. *(Optional, recommended before major/first releases)* Trigger a **dry-run** from GitHub Actions -> **Release** -> **Run workflow** (or via CLI):
   ```bash
   gh workflow run release.yml --ref main -f tag=vX.Y.Z
   ```
   A `workflow_dispatch` run always executes in dry-run mode: it validates versions, packages crates, builds all 8 cross-platform binaries, generates and verifies `SHA256SUMS`, and uploads `release-bundle-vX.Y.Z` without creating a GitHub Release or publishing to `crates.io`.

### 3. Tag and Publish

Pull the passing `main` commit and push an **annotated** tag:

```bash
git checkout main
git pull --ff-only origin main
git tag -a vX.Y.Z -m "Release vX.Y.Z"
git push origin vX.Y.Z
```

For pre-releases (for example `v1.0.0-rc.1`), use the same flow with `version = "1.0.0-rc.1"` in `Cargo.toml` and tag `v1.0.0-rc.1`. The workflow automatically marks the GitHub Release as a pre-release.

### 4. Post-Release Verification

Once `.github/workflows/release.yml` finishes:

1. **Inspect GitHub Release & checksums:**
   ```bash
   gh release view vX.Y.Z
   ```
   Confirm all 8 target archives plus `SHA256SUMS` are attached and the release notes rendered cleanly.
2. **Verify `crates.io` publication:**
   Confirm all 8 crates (`weavr-core`, `weavr-vcs`, `weavr-git`, `weavr-jj`, `weavr-ai`, `weavr-ast`, `weavr-tui`, `weavr-cli`) are live at version `X.Y.Z`.
3. **Verify user install paths:**
   ```bash
   cargo binstall --dry-run weavr-cli
   cargo install --locked weavr-cli --version X.Y.Z
   weavr --version
   ```

---

## Recovery & Rollback

- **Partial `crates.io` publish failure:** Re-running the failed `Release` workflow job is safe and idempotent. `release` updates assets with `--clobber`, and `publish-crates` skips any crate version already present on `crates.io` before continuing in dependency order.
- **Broken release on `crates.io`:** Published versions on `crates.io` are immutable and cannot be overwritten. Yank the affected crate versions and cut a patch release (`vX.Y.(Z+1)`):
  ```bash
  for crate in weavr-cli weavr-tui weavr-ast weavr-ai weavr-jj weavr-git weavr-vcs weavr-core; do
    cargo yank --version X.Y.Z "${crate}"
  done
  ```
