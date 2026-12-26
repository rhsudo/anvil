# List recipes
default:
    @just --list

# Build the UI, then run the service on http://127.0.0.1:7878
run: ui-build
    cargo run -p anvil-server

# Vite dev server with hot reload (run `just serve` alongside, and turn browser access on: README.md)
dev:
    cd packages/web && npm run dev

# Run the service without rebuilding the UI
serve:
    cargo run -p anvil-server

# Build the Svelte static bundle
ui-build:
    cd packages/web && npm run build

# Build the design system's storybook (a static bundle in packages/design-system/dist)
design-build:
    cd packages/design-system && npm run build

# Build the desktop app and open the fresh build. Stop the :7878 server first: two Anvils can't share the database.
app:
    npx tauri build --bundles app
    scripts/sign-app.sh "${CARGO_TARGET_DIR:-target}/release/bundle/macos/Anvil.app"
    open --stderr ~/Library/Logs/Anvil.log "${CARGO_TARGET_DIR:-target}/release/bundle/macos/Anvil.app"

# Make the certificate `app` and `update` sign with, once per Mac, so macOS keeps its privacy answers across builds
signing-cert:
    scripts/sign-app.sh --make-cert

# Anvil's terminals live in the detached helper, so this runs from a Shell session inside Anvil and outlives the restart.
# Pull main, build the app, then quit the running app and open the new build
# Installs a package's dependencies when its lockfile changed in the pull or it has none yet (a new package).
update:
    #!/usr/bin/env bash
    set -euo pipefail
    before=$(git rev-parse HEAD)
    git pull --ff-only
    for d in . packages/web packages/design-system packages/workbench; do
      if [ ! -d "$d/node_modules" ] || ! git diff --quiet "$before" HEAD -- "$d/package-lock.json"; then (cd "$d" && npm ci); fi
    done
    npx tauri build --bundles app
    scripts/sign-app.sh "${CARGO_TARGET_DIR:-target}/release/bundle/macos/Anvil.app"
    osascript -e 'quit app "Anvil"' || true
    sleep 2
    open --stderr ~/Library/Logs/Anvil.log "${CARGO_TARGET_DIR:-target}/release/bundle/macos/Anvil.app"

# Regenerate the TS client from proto/
gen:
    cd packages/web && npm run gen

# Build the workbench's server (Code - OSS reh) for a platform, upload it to Forgejo and print its sha256 for
# packages/workbench/server.json. Once per version or revision, on the Mac (docs/decisions.md, Workbench server).
workbench-server-build platform="darwin-arm64":
    scripts/build-workbench-server.sh {{platform}}

# Fetch the pinned workbench server into target/workbench-server
workbench-server:
    scripts/fetch-workbench-server.sh

# Rust tests
test:
    scripts/in-container.sh cargo test -p anvil-core -p anvil-server

# Format Rust code
fmt:
    cargo fmt --all

# Clippy, buf lint, svelte-check, eslint
lint:
    cargo clippy --all-targets -- -D warnings
    packages/web/node_modules/.bin/buf lint
    cd packages/web && npm run check && npm run lint

# Playwright browser flows
e2e:
    scripts/in-container.sh sh -c 'npx playwright install chromium webkit && npx playwright test'

# Perf measures against large synthetic PRs, report-only (docs/continuous-integration.md, Performance); about a minute
perf:
    scripts/in-container.sh sh -c 'npx playwright install chromium webkit && ANVIL_PERF=1 npx playwright test e2e/perf.spec.ts'

# What a pull request runs in CI
ci:
    scripts/ci.sh light

# What a push to main runs in CI (adds buf breaking and the app's clippy)
ci-full:
    scripts/ci.sh full

# Publish main to the GitHub copy (GH_TOKEN from the environment or this folder's .envrc): `just publish`
publish repo="rhsudo/anvil":
    #!/usr/bin/env bash
    set -euo pipefail
    git pull --ff-only
    if [ -z "${GH_TOKEN:-}" ] && command -v direnv >/dev/null; then eval "$(direnv export bash 2>/dev/null)"; fi
    scripts/publish-github.sh --push {{repo}}

# Run the design system's storybook on its own server, apart from Anvil: http://127.0.0.1:5174
design:
    cd packages/design-system && npm run dev

# Install UI, design system and Playwright dependencies
setup:
    cd packages/web && npm ci
    cd packages/design-system && npm ci
    cd packages/workbench && npm ci
    npm ci
    npx playwright install chromium webkit

# Run a CI workflow locally in Docker with act: `just act` (PR, light) or `just act push` (main, full), `just act schedule` (browser flows)
act event="pull_request":
    # The job never needs Docker itself; mounting the socket breaks under Colima.
    act {{event}} -W .forgejo/workflows -P self-hosted=node:24-bookworm --container-daemon-socket -
